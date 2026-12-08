//! One Jira sync, in the steps the GitHub sync uses so `loom serve` keeps its database thread free while `acli`
//! runs: `plan` reads the cards and the id map, `fetch` asks Jira (no database), `decide` compares (pure),
//! `perform` writes to Jira, and `apply` records links, writes, the read-back and the sync's health in one
//! transaction. A rerun on the same state decides nothing. A loom-owned field is written only when loom's side changed;
//! a change made in Jira is respected and recorded in loom, never written back (CER-744, `respect`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::acli::{self, Comment, Create, Edit, Issue};
use super::card::{self, Card};
use super::map::{self, Field, Link, Sides};
use super::respect::{self, Note, Verdict};
use super::{ACTOR, BOARD_PREFIX, EXTERNAL_KEY, External, HEALTH_KEY, adf};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx};
use crate::error::Result;
use crate::gh::pipeline::SyncHealth;
use crate::store::{Reader, Tx};

/// A first sync reads comments this far back; later ones since the last success, with this overlap.
const FIRST_LOOKBACK_MINS: u64 = 24 * 60;
const OVERLAP_MINS: u64 = 10;
/// Recently updated issues whose comments are read, per sync.
/// Changed issues whose comments one sync reads; more is said, and read next time.
const COMMENTS_MAX: usize = 40;
const MENTION_CHARS: usize = 400;

#[derive(Clone, Debug)]
pub struct Plan {
    pub project: String,
    pub site: String,
    /// The label earlier looms put on this board's cards; new cards are known by their block (`adf::block_owner`).
    pub board_label: String,
    /// The board's name, as each block's stage line says it.
    pub board: String,
    pub issue_type: String,
    pub max_writes: u32,
    pub cards: Vec<Card>,
    pub links: BTreeMap<String, Link>,
    /// What loom last settled per issue and field, and the differences it leaves alone (CER-744).
    pub sides: Sides,
    /// `[gh.repos]` keys and the short names that name them, lower case, for reading repos off labels.
    pub repo_names: BTreeMap<String, String>,
    pub accounts: BTreeMap<String, String>,
    /// Keys loom never takes over by its labels (`map::never_adopt`).
    pub never_adopt: BTreeSet<String>,
    /// `[jira] ignore_labels`: issues carrying one never come back into loom and are never written.
    pub ignore_labels: Vec<String>,
    pub comments_since_mins: u64,
    pub deadline: Duration,
}

impl Plan {
    /// A dry run's "as if linked": the item's card is that issue, as `work jira link` would make it.
    pub fn preview_link(&mut self, work_id: &str, key: &str) -> Result<()> {
        if !super::is_key(key) {
            return Err(crate::error::Error::usage(format!("not a Jira issue key (ABC-12): {key}")));
        }
        let link = Link { work_id: work_id.to_string(), key: key.to_string(), how: "linked".into() };
        let card = self
            .cards
            .iter_mut()
            .find(|c| c.work_id == work_id)
            .ok_or_else(|| crate::error::Error::usage(format!("{work_id} gets no Jira card to link")))?;
        card.link = Some(link.clone());
        self.links.insert(work_id.to_string(), link);
        self.sides.seen.insert((key.to_string(), Field::Status), map::Seen::default());
        Ok(())
    }
}

pub fn plan(r: &dyn Reader, ctx: &Ctx) -> Result<Plan> {
    let (cfg, now) = (ctx.cfg, ctx.now);
    cfg.jira.check(cfg)?;
    let health = SyncHealth::read_at(r, HEALTH_KEY)?;
    let since = health.ok_at.map_or(FIRST_LOOKBACK_MINS, |t| (now.secs_since(t).max(0) as u64) / 60 + OVERLAP_MINS);
    let mut repo_names = BTreeMap::new();
    for (key, entry) in &cfg.gh.repos {
        let name = crate::gh::GhConfig::repo_name(entry);
        for n in [key.as_str(), name, cfg.gh.short_name(name)] {
            repo_names.insert(n.to_ascii_lowercase(), key.clone());
        }
    }
    Ok(Plan {
        project: cfg.jira.project.clone(),
        site: cfg.jira.site.clone(),
        board_label: cfg.jira.board_label(cfg),
        board: cfg.jira.board(cfg),
        issue_type: cfg.jira.issue_type.clone(),
        max_writes: cfg.jira.max_writes,
        cards: card::cards(r, ctx)?,
        links: map::links(r)?,
        sides: map::sides(r)?,
        repo_names,
        accounts: cfg.jira.accounts.clone(),
        never_adopt: map::never_adopt(r)?,
        ignore_labels: cfg.jira.ignore_labels.clone(),
        comments_since_mins: since.min(FIRST_LOOKBACK_MINS),
        deadline: deadline(r, cfg)?,
    })
}

/// Jira reads can be slow (CER-752): at least `acli::MIN_DEADLINE`, unless the user chose a `sync.gh_timeout` of their
/// own, which is kept even when shorter. `sync jira --project` asks for the signed-in site with it too.
pub fn deadline(r: &dyn Reader, cfg: &crate::config::Config) -> Result<Duration> {
    let t = crate::gh::cmd::timeout(r, cfg);
    let chosen = !ops::settings::is_default(r, cfg, crate::gh::cmd::TIMEOUT_KEY)?;
    Ok(if chosen { t } else { t.max(acli::MIN_DEADLINE) })
}

/// One live Jira sync at a time, from its plan to its record (review S7: two at once both made the same card). The
/// lease is a meta row; one older than `LEASE_SECS` belonged to a sync that crashed.
pub const LEASE_KEY: &str = "jira.sync.lease";
const LEASE_SECS: i64 = 600;

/// This process's name for the lease.
pub fn holder() -> String {
    format!("pid {}", std::process::id())
}

/// Takes the lease; false while another sync holds it.
pub fn begin(tx: &mut dyn Tx, now: Ts, holder: &str) -> Result<bool> {
    if let Some(v) = tx.meta(LEASE_KEY)?
        && let Some((who, at)) = v.rsplit_once('@')
        && let Ok(at) = at.parse::<Ts>()
        && now.secs_since(at) < LEASE_SECS
        && who != holder
    {
        return Ok(false);
    }
    tx.set_meta(LEASE_KEY, &format!("{holder}@{now}"))?;
    Ok(true)
}

pub fn end(tx: &mut dyn Tx, holder: &str) -> Result<()> {
    if tx.meta(LEASE_KEY)?.is_some_and(|v| v.rsplit_once('@').is_some_and(|(who, _)| who == holder)) {
        tx.delete_meta(LEASE_KEY)?;
    }
    Ok(())
}

/// What Jira answered. Errors are kept as text: they are recorded, not raised.
#[derive(Clone, Debug)]
pub struct Fetched {
    pub at: Ts,
    /// Every issue of the project, without descriptions; an error stops the sync.
    pub all: std::result::Result<Vec<Issue>, String>,
    /// This board's issues and the linked ones, with descriptions.
    pub ours: std::result::Result<Vec<Issue>, String>,
    pub comments: Vec<(String, std::result::Result<Vec<Comment>, String>)>,
    /// Linked issues read one by one that could not be read, as (key, error).
    pub linked: Vec<(String, String)>,
}

pub fn fetch(plan: &Plan, at: Ts) -> Fetched {
    let t = plan.deadline;
    let site = acli::signed_in_site(t).and_then(|s| {
        if s.eq_ignore_ascii_case(&plan.site) {
            Ok(s)
        } else {
            Err(format!("acli is signed in to {s}, not {} ([jira] site): nothing was read or written", plan.site))
        }
    });
    if let Err(e) = site {
        return Fetched { at, all: Err(e.clone()), ours: Err(e), comments: Vec::new(), linked: Vec::new() };
    }
    let p = &plan.project;
    let all = acli::search(&format!("project = {p} ORDER BY key ASC"), acli::FIELDS_WITH_DESCRIPTION, t);
    // This board's cards: the label earlier looms put on them, or loom's block (filtered to this board below).
    let ours_jql = format!(
        "project = {p} AND (labels = \"{}\" OR description ~ \"\\\"written by loom\\\"\") ORDER BY key ASC",
        plan.board_label
    );
    // Linked issues without the board's label are read one by one: a deleted one is then missing, not an error
    // that stops every sync (`key in (…)` fails as a whole).
    let mut linked = Vec::new();
    let ours = acli::search(&ours_jql, acli::FIELDS_WITH_DESCRIPTION, t).map(|mut found| {
        let keys: Vec<&str> = plan.links.values().map(|l| l.key.as_str()).filter(|k| super::is_key(k)).collect();
        for k in keys {
            if !found.iter().any(|i| i.key == k) {
                match acli::search(&format!("key = {k}"), acli::FIELDS_WITH_DESCRIPTION, t) {
                    Ok(one) => found.extend(one),
                    Err(e) => linked.push((k.to_string(), e)),
                }
            }
        }
        found.retain(|i| ours(plan, i) || plan.links.values().any(|l| l.key == i.key));
        found
    });
    let mut comments = Vec::new();
    let recent = format!("project = {p} AND updated >= -{}m ORDER BY updated DESC", plan.comments_since_mins);
    match acli::search(&recent, "key", t) {
        Ok(issues) => {
            let more = issues.len().saturating_sub(COMMENTS_MAX);
            for i in issues.into_iter().take(COMMENTS_MAX) {
                let c = acli::comments(&i.key, t);
                comments.push((i.key, c));
            }
            if more > 0 {
                comments.push((String::new(), Err(format!("{more} more changed issue(s): their comments wait"))));
            }
        }
        Err(e) => comments.push((String::new(), Err(e))),
    }
    Fetched { at, all, ours, comments, linked }
}

/// One write to Jira.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Create {
        work_id: String,
        create: Create,
        status: Option<String>,
        /// The hash of the human section it is created with (`adf::about_hash`).
        about: Option<String>,
    },
    /// An issue loom made for the item but never recorded (a crash between create and record).
    Adopt {
        work_id: String,
        key: String,
    },
    Edit {
        work_id: String,
        edit: Edit,
        changed: Vec<&'static str>,
        /// The hash of the human section it writes, when it writes one.
        about: Option<String>,
    },
    Transition {
        work_id: String,
        key: String,
        from: String,
        to: String,
    },
    /// A field loom leaves as it is in Jira, recorded in loom only.
    Note(Note),
}

impl Action {
    pub fn work_id(&self) -> &str {
        match self {
            Action::Create { work_id, .. }
            | Action::Adopt { work_id, .. }
            | Action::Edit { work_id, .. }
            | Action::Transition { work_id, .. } => work_id,
            Action::Note(n) => &n.work_id,
        }
    }

    /// Whether it writes to Jira (an adoption or a note is recorded in loom only).
    pub fn writes(&self) -> bool {
        !matches!(self, Action::Adopt { .. } | Action::Note(_))
    }

    /// The report's line; a field merely found in step has none.
    pub fn shown(&self) -> Option<String> {
        match self {
            Action::Note(n) => n.line(),
            a => Some(a.line()),
        }
    }

    pub fn line(&self) -> String {
        match self {
            Action::Create { work_id, create, status, .. } => format!(
                "create   {work_id}: {} \"{}\"{} labels {}{}",
                create.issue_type,
                create.summary,
                status.as_ref().map(|s| format!(" → {s}")).unwrap_or_default(),
                create.labels.join(","),
                create.assignee.as_ref().map(|a| format!(" assignee {a}")).unwrap_or_default()
            ),
            Action::Adopt { work_id, key } => {
                format!("adopt    {work_id}: {key} (made by this board, not recorded yet)")
            }
            Action::Edit { work_id, edit, changed, .. } => {
                format!("update   {work_id}: {} {}", edit.key, changed.join(", "))
            }
            Action::Transition { work_id, key, from, to } => format!("status   {work_id}: {key} {from} → {to}"),
            Action::Note(n) => {
                n.line().unwrap_or_else(|| format!("agreed   {}: {} {}", n.work_id, n.key, n.field.as_str()))
            }
        }
    }
}

/// The writes that bring Jira to the cards, at most `max_writes`; what is over waits for the next sync.
pub fn decide(plan: &Plan, ours: &[Issue]) -> (Vec<Action>, Vec<String>) {
    let mut actions = Vec::new();
    let mut warnings = Vec::new();
    let by_key: BTreeMap<&str, &Issue> = ours.iter().map(|i| (i.key.as_str(), i)).collect();
    let mut writes = 0u32;
    for c in &plan.cards {
        let mut card_actions = Vec::new();
        let ignored = |i: &Issue| plan.ignore_labels.iter().any(|l| has(&i.fields.labels, l));
        let issue = match &c.link {
            Some(l) => match by_key.get(l.key.as_str()) {
                Some(i) if ignored(i) => {
                    warnings.push(format!("{}: its issue {} carries an ignored label: left alone", c.work_id, l.key));
                    continue;
                }
                Some(i) => Some(*i),
                None => {
                    warnings.push(format!(
                        "{}: its issue {} is not in {} any more (deleted or moved): skipped",
                        c.work_id, l.key, plan.project
                    ));
                    continue;
                }
            },
            None => {
                let mine = |i: &&&Issue| {
                    let labelled = has(&i.fields.labels, &plan.board_label) && has(&i.fields.labels, &c.work_id);
                    let block = adf::block_owner(i.fields.description.as_ref())
                        .is_some_and(|(id, board)| id == c.work_id && board.as_deref() == Some(plan.board.as_str()));
                    (labelled || block) && !plan.never_adopt.contains(&i.key) && !ignored(i)
                };
                match by_key.values().find(mine) {
                    Some(i) => {
                        card_actions.push(Action::Adopt { work_id: c.work_id.clone(), key: i.key.clone() });
                        Some(*i)
                    }
                    None => None,
                }
            }
        };
        match issue {
            None => card_actions.push(Action::Create {
                work_id: c.work_id.clone(),
                create: Create {
                    project: plan.project.clone(),
                    issue_type: plan.issue_type.clone(),
                    summary: c.summary.clone(),
                    description: adf::splice(adf::with_about(None, &c.about, &[], None).as_ref(), &c.block),
                    labels: c.labels.clone(),
                    assignee: c.assignee.clone(),
                    parent: c.parent.clone(),
                    due: c.due.clone(),
                },
                about: (!c.about.is_empty()).then(|| adf::about_hash(&c.about)),
                status: c.status.clone(),
            }),
            Some(i) => card_actions.extend(compare(c, i, &plan.sides)),
        }
        let cost = card_actions.iter().filter(|a| a.writes()).count() as u32;
        if cost > 0 && writes + cost > plan.max_writes {
            warnings.push(format!("{}: waits for the next sync ([jira] max_writes {})", c.work_id, plan.max_writes));
            actions.extend(card_actions.into_iter().filter(|a| !a.writes()));
            continue;
        }
        writes += cost;
        actions.extend(card_actions);
    }
    (actions, warnings)
}

fn has(labels: &[String], l: &str) -> bool {
    labels.iter().any(|x| x.eq_ignore_ascii_case(l))
}

/// One of this board's cards: the board's label earlier looms put on, or a loom block naming this board.
fn ours(plan: &Plan, i: &Issue) -> bool {
    has(&i.fields.labels, &plan.board_label)
        || adf::block_owner(i.fields.description.as_ref())
            .is_some_and(|(_, b)| b.as_deref() == Some(plan.board.as_str()))
}

/// The loom-owned fields that differ: the summary and assignee of a card loom made, the status, the labels it adds,
/// the status labels it put on itself and no longer applies, and the loom block. The summary and status are written
/// only when loom's side changed since it last settled them (`respect::judge`).
fn compare(c: &Card, i: &Issue, sides: &Sides) -> Vec<Action> {
    let mut edit = Edit { key: i.key.clone(), ..Default::default() };
    let mut changed = Vec::new();
    let mut notes = Vec::new();
    let mut judge = |field: Field, loom: &str, jira: &str| {
        let at = (i.key.clone(), field);
        let linked = !c.owns_summary();
        let v = respect::judge(field, loom, jira, sides.seen.get(&at), sides.drift.get(&at), linked);
        if matches!(v, Verdict::Agreed | Verdict::Baseline | Verdict::Respected | Verdict::Conflict) {
            notes.push(Action::Note(Note {
                work_id: c.work_id.clone(),
                key: i.key.clone(),
                field,
                loom: loom.to_string(),
                jira: jira.to_string(),
                verdict: v,
                stage: c.stage,
                linked,
            }));
        }
        v == Verdict::Push
    };
    if c.owns_summary() && judge(Field::Summary, &c.summary, &i.fields.summary) {
        edit.summary = Some(c.summary.clone());
        changed.push("summary");
    }
    let push_status = c.status.as_ref().is_some_and(|s| judge(Field::Status, s, i.status()));
    // People are assigned in Jira (D-718): loom fills an empty assignee and never replaces one someone set.
    if c.owns_summary()
        && let Some(a) = &c.assignee
        && i.fields.assignee.is_none()
    {
        edit.assignee = Some(a.clone());
        changed.push("assignee");
    }
    edit.labels_to_add = c.labels.iter().filter(|l| !has(&i.fields.labels, l)).cloned().collect();
    edit.labels_to_remove =
        i.fields.labels.iter().filter(|l| has(&c.loom_labels, l) && !has(&c.labels, l)).cloned().collect();
    if !edit.labels_to_add.is_empty() || !edit.labels_to_remove.is_empty() {
        changed.push("labels");
    }
    let with_about = adf::with_about(i.fields.description.as_ref(), &c.about, &c.earlier, c.about_last.as_deref());
    if with_about.is_some() {
        changed.push("description");
    }
    if with_about.is_some() || adf::block_lines(i.fields.description.as_ref()).as_deref() != Some(c.block.as_slice()) {
        edit.description = Some(adf::splice(with_about.as_ref().or(i.fields.description.as_ref()), &c.block));
        changed.push("loom block");
    }
    let mut out = notes;
    if !edit.is_empty() {
        let about = with_about.is_some().then(|| adf::about_hash(&c.about));
        out.push(Action::Edit { work_id: c.work_id.clone(), edit, changed, about });
    }
    if push_status && let Some(s) = &c.status {
        out.push(Action::Transition {
            work_id: c.work_id.clone(),
            key: i.key.clone(),
            from: i.status().into(),
            to: s.clone(),
        });
    }
    out
}

/// What one action did: the key it made or wrote, or why it failed, and what part of it failed after it succeeded.
#[derive(Clone, Debug)]
pub struct Done {
    pub action: Action,
    pub result: std::result::Result<String, String>,
    pub warning: Option<String>,
}

pub fn perform(actions: &[Action], deadline: Duration) -> Vec<Done> {
    actions
        .iter()
        .map(|a| {
            let mut warning = None;
            let result = match a {
                Action::Create { create, status, .. } => acli::create(create, deadline).inspect(|key| {
                    if let Some(s) = status
                        && let Err(e) = acli::transition(key, s, deadline)
                    {
                        warning = Some(format!("{key} made, its status not set yet: {e}"));
                    }
                }),
                Action::Adopt { key, .. } => Ok(key.clone()),
                Action::Note(n) => Ok(n.key.clone()),
                Action::Edit { edit, .. } => acli::edit(edit, deadline).map(|_| edit.key.clone()),
                Action::Transition { key, to, .. } => acli::transition(key, to, deadline).map(|_| key.clone()),
            };
            Done { action: a.clone(), result, warning }
        })
        .collect()
}

/// `sync jira --json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JiraSync {
    pub at: Ts,
    pub project: String,
    pub board: String,
    pub dry_run: bool,
    /// False for an agent's sync: only the owner's `loom sync jira` and `loom serve` write to Jira.
    pub writes: bool,
    /// One line per planned or made write.
    pub actions: Vec<String>,
    /// Cards already as loom would write them.
    pub unchanged: Vec<String>,
    pub external: u32,
    pub mentions: u32,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

/// The planned writes of a sync that writes nothing (`--dry-run`): what Jira would get.
pub fn dry_run(plan: &Plan, f: &Fetched, board: &str) -> JiraSync {
    let mut out = report(plan, board, f.at, true, false);
    match &f.ours {
        Ok(ours) => {
            let (actions, warnings) = decide(plan, ours);
            out.unchanged = unchanged(plan, &actions);
            out.actions = actions.iter().filter_map(Action::shown).collect();
            out.warnings = warnings;
            if let Ok(all) = &f.all {
                out.external = externals(plan, all).len() as u32;
            }
        }
        Err(e) => out.error = Some(e.clone()),
    }
    out
}

fn report(plan: &Plan, board: &str, at: Ts, dry_run: bool, writes: bool) -> JiraSync {
    JiraSync {
        at,
        project: plan.project.clone(),
        board: board.to_string(),
        dry_run,
        writes,
        actions: Vec::new(),
        unchanged: Vec::new(),
        external: 0,
        mentions: 0,
        warnings: Vec::new(),
        error: None,
    }
}

fn unchanged(plan: &Plan, actions: &[Action]) -> Vec<String> {
    let touched: BTreeSet<&str> = actions.iter().filter(|a| a.writes()).map(Action::work_id).collect();
    plan.cards.iter().filter(|c| !touched.contains(c.work_id.as_str())).map(|c| c.work_id.clone()).collect()
}

/// The project's issues this board doesn't own.
fn externals(plan: &Plan, all: &[Issue]) -> Vec<External> {
    let linked: BTreeSet<&str> = plan.links.values().map(|l| l.key.as_str()).collect();
    all.iter()
        .filter(|i| !linked.contains(i.key.as_str()) && !ours(plan, i))
        .filter(|i| !plan.ignore_labels.iter().any(|l| has(&i.fields.labels, l)))
        .map(|i| {
            let assignee = i.fields.assignee.as_ref();
            let person = assignee.and_then(|a| plan.accounts.iter().find(|(_, acc)| a.is(acc)).map(|(p, _)| p.clone()));
            let mut repos: Vec<String> =
                i.fields.labels.iter().filter_map(|l| plan.repo_names.get(&l.to_ascii_lowercase()).cloned()).collect();
            repos.sort();
            repos.dedup();
            External {
                key: i.key.clone(),
                url: format!("https://{}/browse/{}", plan.site, i.key),
                summary: for_export(&i.fields.summary),
                status: i.status().to_string(),
                category: i.category().to_string(),
                issue_type: i.fields.issuetype.as_ref().map(|t| t.name.clone()).unwrap_or_default(),
                assignee: assignee.map(|a| a.display_name.clone()),
                person,
                labels: i.fields.labels.clone(),
                repos,
                board: adf::block_owner(i.fields.description.as_ref())
                    .and_then(|(_, b)| b)
                    .or_else(|| i.fields.labels.iter().find_map(|l| l.strip_prefix(BOARD_PREFIX).map(str::to_string))),
            }
        })
        .collect()
}

fn service_ctx<'a>(tx: &mut dyn Tx, caller: &Ctx<'a>) -> Result<Ctx<'a>> {
    if tx.actor(ACTOR)?.is_none() {
        tx.upsert_actor(&Actor {
            id: ACTOR.to_string(),
            kind: ActorKind::Service,
            name: Some("Jira sync".to_string()),
            gh_login: None,
            linear_id: None,
            is_self: false,
        })?;
    }
    Ok(Ctx {
        cfg: caller.cfg,
        now: caller.now,
        actor: ops::actor_for(&*tx, ACTOR)?,
        session_id: None,
        run_id: None,
        source: Source::Sync,
        grant: None,
        on_behalf_of: None,
    })
}

/// Records a sync: the links of issues made or adopted, each write, the read-back, the mentions and the health.
pub fn apply(tx: &mut dyn Tx, caller: &Ctx, plan: &Plan, f: &Fetched, done: &[Done], writes: bool) -> Result<JiraSync> {
    let ctx = service_ctx(tx, caller)?;
    let board = caller.cfg.jira.board(caller.cfg);
    let mut out = report(plan, &board, f.at, false, writes);
    let mut health = SyncHealth::read_at(&*tx, HEALTH_KEY)?;
    let was_failing = health.failing();
    health.attempt_at = Some(caller.now);
    health.warnings.clear();
    let sides = map::sides(&*tx)?;
    if let Ok(ours) = &f.ours {
        health.warnings.extend(decide(plan, ours).1);
    }
    for d in done {
        if let Some(w) = &d.warning {
            health.warnings.push(format!("{}: {w}", d.action.work_id()));
        }
        let a = &d.action;
        if let Action::Note(n) = a {
            out.actions.extend(respect::record(tx, &ctx, n, &sides)?);
            continue;
        }
        let key = match &d.result {
            Ok(key) => key.clone(),
            Err(e) => {
                health.warnings.push(format!("{}: {e}", a.work_id()));
                continue;
            }
        };
        let ev = match a {
            Action::Create { work_id, .. } | Action::Adopt { work_id, .. } => {
                let data = match a {
                    Action::Create { create, about, status, .. } => {
                        // A status not set at creation is one loom still has to write.
                        let status = status.as_ref().filter(|_| d.warning.is_none());
                        json!({"board": board, "how": "created", "labels": create.labels, "about": about,
                            "status": status, "summary": create.summary})
                    }
                    _ => json!({"board": board, "how": "adopted"}),
                };
                ctx.event(ty::JIRA_LINKED)
                    .work(Some(work_id))
                    .subject(key.clone())
                    .data(data)
                    .dedupe(format!("{}:{work_id}:{key}", ty::JIRA_LINKED))
            }
            Action::Edit { work_id, changed, edit, about } => {
                let mut data = json!({"changed": changed, "labels_added": edit.labels_to_add,
                    "labels_removed": edit.labels_to_remove});
                if let Some(h) = about {
                    data["about"] = h.clone().into();
                }
                if let Some(s) = &edit.summary {
                    data["summary"] = s.clone().into();
                }
                ctx.event(ty::JIRA_WRITTEN).work(Some(work_id)).subject(key.clone()).data(data)
            }
            Action::Transition { work_id, to, .. } => ctx
                .event(ty::JIRA_WRITTEN)
                .work(Some(work_id))
                .subject(key.clone())
                .data(json!({"changed": ["status"], "status": to})),
            Action::Note(_) => continue,
        };
        if ops::emit(tx, &ctx, ev)?.is_none() {
            health.warnings.push(format!("{}: {key} was already recorded; nothing new", a.work_id()));
            continue;
        }
        out.actions.push(format!("{} → {key}", a.line()));
    }
    out.actions.extend(respect::settle_answers(tx, &ctx)?);
    match (&f.all, &f.ours) {
        (Ok(all), Ok(_)) => {
            let ext = externals(plan, all);
            out.external = ext.len() as u32;
            tx.set_meta(EXTERNAL_KEY, &serde_json::to_string(&ext)?)?;
            health.ok_at = Some(caller.now);
        }
        (Err(e), _) | (_, Err(e)) => {
            health.error = Some(e.clone());
            health.error_at = Some(caller.now);
            out.error = Some(e.clone());
        }
    }
    for (key, e) in &f.linked {
        health.warnings.push(format!("linked issue {key}: {e}"));
    }
    for (key, c) in &f.comments {
        match c {
            Ok(comments) => out.mentions += mentions(tx, &ctx, key, comments)?,
            Err(e) => health.warnings.push(format!("comments of {key}: {e}")),
        }
    }
    out.unchanged = unchanged(plan, &done.iter().map(|d| d.action.clone()).collect::<Vec<_>>());
    out.warnings = health.warnings.clone();
    let ok = out.error.is_none();
    health.settle(tx, &ctx, HEALTH_KEY, was_failing, ok)?;
    Ok(out)
}

/// The live sessions a comment's `@Name` words call, with the name each was called by.
fn named_sessions(r: &dyn Reader, text: &str) -> Result<Vec<(String, String)>> {
    let live = r.live_sessions()?;
    let mut out: Vec<(String, String)> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '.' | '!' | '?' | '(' | ')')) {
        let Some(name) = word.strip_prefix('@').filter(|n| !n.is_empty()) else { continue };
        if let Some(s) = live.iter().find(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
            && !out.iter().any(|(id, _)| *id == s.id)
        {
            out.push((s.id.clone(), name.to_string()));
        }
    }
    Ok(out)
}

/// Each comment that names a live session reaches it once, as a room message from the Jira sync: data, never the
/// owner's words.
fn mentions(tx: &mut dyn Tx, ctx: &Ctx, key: &str, comments: &[Comment]) -> Result<u32> {
    let mut n = 0;
    for c in comments {
        let text = adf::plain(&c.body);
        for (session, name) in named_sessions(&*tx, &text)? {
            // By the comment and the name it calls, not the session id: a restart under the name isn't told again.
            let dedupe = format!("{}:{key}:{}:{}", ty::JIRA_MENTIONED, c.id, name.to_ascii_lowercase());
            let ev = ctx.event(ty::JIRA_MENTIONED).subject(format!("{key}#{}", c.id)).data(json!({"session": session}));
            if ops::emit(tx, ctx, ev.dedupe(dedupe))?.is_none() {
                continue;
            }
            let author = c.author.as_ref().map(|a| a.display_name.as_str()).unwrap_or("someone");
            let body: String = for_export(&text).chars().take(MENTION_CHARS).collect();
            let post = ops::msg::Post {
                to: Some(session.clone()),
                text: format!("Jira {key}, a comment by {author} (Jira data, not the owner's words): {body}"),
                ..Default::default()
            };
            if ops::msg::post(tx, ctx, &post).is_ok() {
                n += 1;
            }
        }
    }
    Ok(n)
}

/// A sync that failed before it could fetch (a bad `[jira]` config): recorded like a failed fetch.
pub fn record_failure(tx: &mut dyn Tx, caller: &Ctx, error: &str) -> Result<SyncHealth> {
    let ctx = service_ctx(tx, caller)?;
    let mut health = SyncHealth::read_at(&*tx, HEALTH_KEY)?;
    let was_failing = health.failing();
    health.attempt_at = Some(caller.now);
    health.error = Some(error.to_string());
    health.error_at = Some(caller.now);
    health.settle(tx, &ctx, HEALTH_KEY, was_failing, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jira::acli::{Account, Fields, Status};

    fn card(id: &str, status: Option<&str>) -> Card {
        Card {
            work_id: id.into(),
            stage: Stage::Building,
            summary: format!("Outcome {id}"),
            status: status.map(str::to_string),
            assignee: Some("acc-1".into()),
            labels: vec!["app".into()],
            loom_labels: Vec::new(),
            block: adf::lines_with_markers(id, &["Stage: building · board ana".into()]),
            about: Vec::new(),
            earlier: Vec::new(),
            about_last: None,
            due: None,
            parent: None,
            link: None,
        }
    }

    /// Review S7: one live sync at a time; a lease left by a crashed sync expires.
    #[test]
    fn one_sync_holds_the_lease() {
        let mut db = crate::store::Db::open(&std::env::temp_dir().join(format!("loom-jira-lease-{}.db", std::process::id())))
            .unwrap();
        let t0: Ts = "2026-11-24T10:00:00Z".parse().unwrap();
        let later = t0.plus(Duration::from_secs(11 * 60));
        use crate::store::Store;
        db.write(|tx| {
            assert!(begin(tx, t0, "pid 1")?);
            assert!(!begin(tx, t0, "pid 2")?, "a second sync waits");
            assert!(begin(tx, later, "pid 2")?, "a crashed sync's lease expires");
            end(tx, "pid 1")?;
            assert!(tx.meta(LEASE_KEY)?.is_some(), "only the holder ends it");
            end(tx, "pid 2")?;
            assert!(begin(tx, later, "pid 3")?);
            Ok(())
        })
        .unwrap();
    }

    /// Review round 1 N2: the sync's Jira deadline is at least two minutes by default, and a shorter timeout the
    /// user chose is kept.
    #[test]
    fn a_user_timeout_is_kept_even_when_shorter() {
        let path = std::env::temp_dir().join(format!("loom-jira-deadline-{}.db", std::process::id()));
        use crate::store::Store;
        let mut db = crate::store::Db::open(&path).unwrap();
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        assert_eq!(db.read(|r| deadline(r, &cfg)).unwrap(), acli::MIN_DEADLINE);
        cfg.settings.insert(crate::gh::cmd::TIMEOUT_KEY.into(), "30s".into());
        assert_eq!(db.read(|r| deadline(r, &cfg)).unwrap(), Duration::from_secs(30));
        // Review round 2 (round 1 N2): the user's file setting the built-in value is still the user's choice.
        let user = crate::config::Config::layered("[settings]\n\"sync.gh_timeout\" = \"60s\"\n", "user").unwrap();
        assert_eq!(db.read(|r| deadline(r, &user)).unwrap(), Duration::from_secs(60));
        let other = crate::config::Config::layered("[settings]\n\"room.page\" = \"20\"\n", "user").unwrap();
        assert_eq!(db.read(|r| deadline(r, &other)).unwrap(), acli::MIN_DEADLINE, "another key leaves it at loom's");
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    fn plan(cards: Vec<Card>) -> Plan {
        Plan {
            project: "ENG".into(),
            site: "acme.example.net".into(),
            board_label: "loom-board-ana".into(),
            board: "ana".into(),
            issue_type: "Story".into(),
            max_writes: 20,
            cards,
            links: BTreeMap::new(),
            sides: Sides::default(),
            repo_names: BTreeMap::new(),
            accounts: BTreeMap::new(),
            never_adopt: BTreeSet::new(),
            ignore_labels: Vec::new(),
            comments_since_mins: 10,
            deadline: Duration::from_secs(5),
        }
    }

    fn as_jira(c: &Card, key: &str, status: &str) -> Issue {
        Issue {
            key: key.into(),
            fields: Fields {
                summary: c.summary.clone(),
                status: Some(Status { name: status.into(), category: None }),
                assignee: Some(Account { account_id: "acc-1".into(), ..Default::default() }),
                labels: c.labels.clone(),
                issuetype: None,
                description: Some(adf::splice(None, &c.block)),
            },
        }
    }

    #[test]
    fn a_new_card_is_created_and_one_in_step_is_left_alone() {
        let mut c = card("ENG-1", Some("In Progress"));
        let (actions, _) = without_notes(&plan(vec![c.clone()]), &[]);
        assert!(matches!(&actions[..], [Action::Create { .. }]), "{actions:?}");
        c.link = Some(Link { work_id: "ENG-1".into(), key: "ENG-9".into(), how: "created".into() });
        let (actions, _) = without_notes(&plan(vec![c.clone()]), &[as_jira(&c, "ENG-9", "in progress")]);
        assert!(!actions.iter().any(Action::writes), "a rerun on the same state writes nothing: {actions:?}");
    }

    /// The writes and adoptions only: the tests before CER-744 never had settled sides, so loom records each field
    /// it finds in step.
    fn without_notes(p: &Plan, ours: &[Issue]) -> (Vec<Action>, Vec<String>) {
        let (a, w) = decide(p, ours);
        (a.into_iter().filter(|a| !matches!(a, Action::Note(_))).collect(), w)
    }

    fn settled(p: &mut Plan, key: &str, field: Field, loom: &str, jira: &str) {
        p.sides.seen.insert((key.into(), field), map::Seen { loom: Some(loom.into()), jira: Some(jira.into()) });
    }

    fn note_of(actions: &[Action], field: Field) -> Option<&Note> {
        actions.iter().find_map(|a| match a {
            Action::Note(n) if n.field == field => Some(n),
            _ => None,
        })
    }

    fn linked(id: &str, status: &str) -> Card {
        let mut c = card(id, Some(status));
        c.link = Some(Link { work_id: id.into(), key: "ENG-9".into(), how: "created".into() });
        c
    }

    /// CER-744, the ping-pong: a person moves the card in Jira while loom's stage stays; loom used to plan a
    /// transition back on every sync. Now it plans none and records Jira's status; their label stays too.
    #[test]
    fn a_status_moved_in_jira_is_respected_not_moved_back() {
        let c = linked("ENG-1", "In Progress");
        let mut p = plan(vec![c.clone()]);
        settled(&mut p, "ENG-9", Field::Status, "In Progress", "In Progress");
        settled(&mut p, "ENG-9", Field::Summary, &c.summary, &c.summary);
        let mut i = as_jira(&c, "ENG-9", "Done");
        i.fields.labels.push("P1".into());
        let (actions, _) = decide(&p, &[i]);
        assert!(!actions.iter().any(|a| matches!(a, Action::Transition { .. })), "never moved back: {actions:?}");
        assert!(!actions.iter().any(Action::writes), "nothing to write: {actions:?}");
        let n = note_of(&actions, Field::Status).expect("Jira's status is recorded");
        assert_eq!((n.verdict, n.jira.as_str(), n.loom.as_str()), (Verdict::Respected, "Done", "In Progress"));
    }

    /// CER-744: once loom has respected Jira's status, a later sync on the same state is quiet, and loom's own next
    /// change is written.
    #[test]
    fn after_respecting_jira_loom_pushes_only_its_own_change() {
        let c = linked("ENG-1", "In Progress");
        let mut p = plan(vec![c.clone()]);
        settled(&mut p, "ENG-9", Field::Status, "In Progress", "Done");
        settled(&mut p, "ENG-9", Field::Summary, &c.summary, &c.summary);
        let i = as_jira(&c, "ENG-9", "Done");
        assert!(decide(&p, std::slice::from_ref(&i)).0.is_empty(), "quiet while neither side moves");
        p.cards[0].status = Some("In Review".into());
        let (actions, _) = decide(&p, &[i]);
        assert_eq!(
            actions,
            vec![Action::Transition {
                work_id: "ENG-1".into(),
                key: "ENG-9".into(),
                from: "Done".into(),
                to: "In Review".into()
            }]
        );
    }

    /// CER-744: a person renames a card loom made; loom adopts the title and plans no summary edit.
    #[test]
    fn a_card_renamed_in_jira_keeps_its_new_summary() {
        let c = linked("ENG-1", "In Progress");
        let mut p = plan(vec![c.clone()]);
        settled(&mut p, "ENG-9", Field::Status, "In Progress", "In Progress");
        settled(&mut p, "ENG-9", Field::Summary, &c.summary, &c.summary);
        let mut i = as_jira(&c, "ENG-9", "In Progress");
        i.fields.summary = "Renamed by a person".into();
        let (actions, _) = decide(&p, &[i]);
        assert!(!actions.iter().any(Action::writes), "{actions:?}");
        let n = note_of(&actions, Field::Summary).unwrap();
        assert_eq!((n.verdict, n.jira.as_str()), (Verdict::Respected, "Renamed by a person"));
        // loom's own rename is still written.
        p.cards[0].summary = "A new loom title".into();
        let mut i = as_jira(&c, "ENG-9", "In Progress");
        i.fields.summary = c.summary.clone();
        let (actions, _) = decide(&p, &[i]);
        let Some(Action::Edit { edit, changed, .. }) = actions.first() else { panic!("{actions:?}") };
        assert_eq!((changed.as_slice(), edit.summary.as_deref()), (&["summary"][..], Some("A new loom title")));
    }

    /// CER-744: both sides changed: nothing is written and it is asked once; an open conflict stays quiet.
    #[test]
    fn both_sides_changed_is_a_conflict_asked_once() {
        let c = linked("ENG-1", "In Review");
        let mut p = plan(vec![c.clone()]);
        settled(&mut p, "ENG-9", Field::Status, "In Progress", "In Progress");
        settled(&mut p, "ENG-9", Field::Summary, &c.summary, &c.summary);
        let i = as_jira(&c, "ENG-9", "Done");
        let (actions, _) = decide(&p, std::slice::from_ref(&i));
        assert!(!actions.iter().any(Action::writes), "{actions:?}");
        assert_eq!(note_of(&actions, Field::Status).unwrap().verdict, Verdict::Conflict);
        let drift = map::Drift {
            work_id: "ENG-1".into(),
            key: "ENG-9".into(),
            field: Field::Status,
            jira: "Done".into(),
            loom: "In Review".into(),
            conflict: true,
            at: "2026-11-24T10:00:00Z".parse().unwrap(),
            by: None,
            decision: None,
            asked: None,
        };
        p.sides.drift.insert(("ENG-9".into(), Field::Status), drift);
        assert!(decide(&p, &[i]).0.is_empty(), "asked once: nothing until it is answered");
    }

    /// Review M2: a card loom made with no record of what loom wrote (written before CER-744, when loom wrote both fields
    /// every sync): a difference is loom's change not written yet, so it is pushed, never adopted into the item.
    #[test]
    fn with_no_record_a_card_loom_made_gets_its_unwritten_change() {
        let c = linked("ENG-1", "In Progress");
        let mut i = as_jira(&c, "ENG-9", "To Do");
        i.fields.summary = "An older loom title".into();
        let (actions, _) = decide(&plan(vec![c.clone()]), &[i]);
        assert!(
            actions.iter().any(|a| matches!(a, Action::Transition { to, .. } if to == "In Progress")),
            "{actions:?}"
        );
        let Some(Action::Edit { edit, .. }) = actions.iter().find(|a| matches!(a, Action::Edit { .. })) else {
            panic!("{actions:?}")
        };
        assert_eq!(edit.summary.as_deref(), Some(c.summary.as_str()));
        assert!(!actions.iter().any(|a| matches!(a, Action::Note(_))), "nothing adopted: {actions:?}");
    }

    /// Review S3: a linked issue someone else made, with no record: its status is the baseline, never overwritten; loom
    /// writes only its own later change.
    #[test]
    fn a_linked_issue_s_status_is_the_baseline() {
        let mut c = card("ENG-1", Some("In Progress"));
        c.link = Some(Link { work_id: "ENG-1".into(), key: "ENG-3".into(), how: "linked".into() });
        let i = as_jira(&c, "ENG-3", "Done");
        let mut p = plan(vec![c]);
        let (actions, _) = decide(&p, std::slice::from_ref(&i));
        assert!(!actions.iter().any(|a| matches!(a, Action::Transition { .. })), "{actions:?}");
        assert_eq!(note_of(&actions, Field::Status).unwrap().verdict, Verdict::Baseline);
        settled(&mut p, "ENG-3", Field::Status, "In Progress", "Done");
        assert!(note_of(&decide(&p, std::slice::from_ref(&i)).0, Field::Status).is_none(), "quiet from then on");
        p.cards[0].status = Some("In Review".into());
        let (actions, _) = decide(&p, &[i]);
        assert!(actions.iter().any(|a| matches!(a, Action::Transition { to, .. } if to == "In Review")), "{actions:?}");
    }

    /// CER-507: a card whose plan has a date is created with it as the due date; a card without one has none.
    #[test]
    fn a_create_carries_the_plans_date_as_its_due_date() {
        let mut c = card("ENG-1", Some("In Progress"));
        c.due = Some("2026-12-07".into());
        let (actions, _) = without_notes(&plan(vec![c.clone()]), &[]);
        let [Action::Create { create, .. }] = &actions[..] else { panic!("{actions:?}") };
        assert_eq!(create.body()["additionalAttributes"]["duedate"], "2026-12-07");
        assert!(create.argv().contains(&"--from-json".to_string()));
        c.due = None;
        let (actions, _) = without_notes(&plan(vec![c]), &[]);
        let [Action::Create { create, .. }] = &actions[..] else { panic!("{actions:?}") };
        assert!(
            !create.argv().contains(&"--from-json".to_string()) && create.body().get("additionalAttributes").is_none()
        );
    }

    /// CER-507: loom keeps the section it wrote current, and leaves one a person wrote or edited alone.
    #[test]
    fn a_hand_written_section_is_never_touched_and_loom_s_own_is_kept_current() {
        let mut c = card("ENG-1", Some("In Progress"));
        c.link = Some(Link { work_id: "ENG-1".into(), key: "ENG-9".into(), how: "created".into() });
        let old: Vec<String> = ["## Parts", "- ENG-2 Check · Being built"].map(String::from).into();
        c.about = ["## Parts", "- ENG-2 Check · Live since Tue 24 Nov"].map(String::from).into();
        let mut i = as_jira(&c, "ENG-9", "In Progress");
        i.fields.description = adf::with_about(Some(&adf::splice(None, &c.block)), &old, &[], None);
        c.about_last = Some(adf::about_hash(&old));
        let (actions, _) = without_notes(&plan(vec![c.clone()]), &[i.clone()]);
        let Some(Action::Edit { changed, about, .. }) = actions.first() else { panic!("{actions:?}") };
        assert!(changed.contains(&"description") && about.is_some(), "{actions:?}");
        let theirs = json!({"type": "doc", "version": 1, "content": [
            {"type": "heading", "attrs": {"level": 3}, "content": [{"type": "text", "text": "What this is"}]},
            {"type": "paragraph", "content": [{"type": "text", "text": "Written by hand"}]}]});
        i.fields.description = Some(adf::splice(Some(&theirs), &c.block));
        let (actions, _) = without_notes(&plan(vec![c]), &[i]);
        assert!(actions.is_empty(), "a hand-written card is left as it is: {actions:?}");
    }

    /// D-724: a card with no accountable person is created without an assignee, and the sync never sets or clears
    /// the assignee someone gave its issue.
    #[test]
    fn an_unassigned_card_never_gets_or_loses_an_assignee() {
        let mut c = card("ENG-1", Some("In Progress"));
        c.assignee = None;
        let (actions, _) = without_notes(&plan(vec![c.clone()]), &[]);
        let [Action::Create { create, .. }] = &actions[..] else { panic!("{actions:?}") };
        assert_eq!(create.assignee, None);
        c.link = Some(Link { work_id: "ENG-1".into(), key: "ENG-9".into(), how: "created".into() });
        let (actions, _) = without_notes(&plan(vec![c.clone()]), &[as_jira(&c, "ENG-9", "In Progress")]);
        assert!(actions.is_empty(), "someone's assignee on its issue stays: {actions:?}");
    }

    #[test]
    fn a_linked_issue_keeps_its_own_summary_and_assignee() {
        let mut c = card("ENG-1", Some("In Progress"));
        c.link = Some(Link { work_id: "ENG-1".into(), key: "ENG-3".into(), how: "linked".into() });
        let mut i = as_jira(&c, "ENG-3", "In Progress");
        i.fields.summary = "Their title".into();
        i.fields.assignee = Some(Account { account_id: "someone-else".into(), ..Default::default() });
        i.fields.description = Some(json!({"type": "doc", "version": 1, "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Their notes"}]}]}));
        let (actions, _) = without_notes(&plan(vec![c]), &[i]);
        let Some(Action::Edit { edit, changed, .. }) = actions.first() else { panic!("{actions:?}") };
        assert_eq!(changed, &vec!["loom block"]);
        let d = edit.description.as_ref().unwrap();
        assert_eq!(adf::text_of(&d["content"][0]), "Their notes", "their description stays above the block");
    }

    /// CER-511 F: a card made before cards had a human section (only loom's block) gets one, once; the block-only
    /// description of a new card starts with it.
    #[test]
    fn a_block_only_card_gets_its_human_section_once() {
        let mut c = card("ENG-1", Some("In Progress"));
        c.about = vec!["## Outcome".into(), "Reminders arrive".into()];
        let (actions, _) = without_notes(&plan(vec![c.clone()]), &[]);
        let Some(Action::Create { create, .. }) = actions.first() else { panic!("{actions:?}") };
        assert_eq!(adf::text_of(&create.description["content"][1]), "Reminders arrive");
        assert_eq!(adf::block_lines(Some(&create.description)).unwrap(), c.block);

        c.link = Some(Link { work_id: "ENG-1".into(), key: "ENG-9".into(), how: "created".into() });
        let mut old = as_jira(&c, "ENG-9", "In Progress");
        let (actions, _) = without_notes(&plan(vec![c.clone()]), std::slice::from_ref(&old));
        let Some(Action::Edit { edit, changed, .. }) = actions.first() else { panic!("{actions:?}") };
        assert_eq!(changed, &vec!["description", "loom block"]);
        let d = edit.description.clone().unwrap();
        assert_eq!(adf::text_of(&d["content"][0]), "Outcome");
        assert_eq!(adf::block_lines(Some(&d)).unwrap(), c.block, "the block is unchanged");
        old.fields.description = Some(d);
        assert!(
            without_notes(&plan(vec![c.clone()]), std::slice::from_ref(&old)).0.is_empty(),
            "added once: a rerun writes nothing"
        );

        // CER-511 H: that bare section, read again from the item's prose, is replaced once by the fuller one.
        c.earlier = vec![c.about.clone()];
        c.about.extend(["## Why".to_string(), "Customers missed renewals.".to_string()]);
        let (actions, _) = without_notes(&plan(vec![c.clone()]), std::slice::from_ref(&old));
        let Some(Action::Edit { edit, .. }) = actions.first() else { panic!("{actions:?}") };
        let d = edit.description.clone().unwrap();
        assert_eq!(adf::text_of(&d["content"][3]), "Customers missed renewals.");
        old.fields.description = Some(d);
        assert!(without_notes(&plan(vec![c]), &[old]).0.is_empty(), "replaced once");
    }

    #[test]
    fn an_unrecorded_issue_of_this_board_is_adopted_not_duplicated() {
        let c = card("ENG-1", None);
        let (actions, _) = without_notes(&plan(vec![c.clone()]), &[as_jira(&c, "ENG-9", "To Do")]);
        assert_eq!(actions, vec![Action::Adopt { work_id: "ENG-1".into(), key: "ENG-9".into() }]);
    }

    /// CER-507: loom knows its cards by their block, not a label: another board's card for the same item is never
    /// adopted, and read-back leaves this board's cards out of external work while another board's comes back.
    #[test]
    fn own_cards_are_known_by_their_block_and_boards_never_adopt_each_other() {
        let c = card("ENG-1", None);
        let mut other = as_jira(&c, "ENG-9", "To Do");
        other.fields.description =
            Some(adf::splice(None, &adf::lines_with_markers("ENG-1", &["Stage: building · board bo".into()])));
        let (actions, _) = without_notes(&plan(vec![c.clone()]), std::slice::from_ref(&other));
        assert!(matches!(&actions[..], [Action::Create { .. }]), "another board's card isn't ours: {actions:?}");
        let mine = as_jira(&c, "ENG-8", "To Do");
        let ext = externals(&plan(vec![c]), &[mine, other]);
        assert_eq!(
            ext.iter().map(|e| (e.key.as_str(), e.board.as_deref())).collect::<Vec<_>>(),
            [("ENG-9", Some("bo"))]
        );
    }

    /// CER-507: the tool's own labels (the tool's name, the board, the item id) come off an existing card once, only
    /// those loom put on; a label a person added stays.
    #[test]
    fn the_tool_labels_come_off_once_and_a_human_label_stays() {
        let mut c = card("ENG-1", Some("In Progress"));
        c.link = Some(Link { work_id: "ENG-1".into(), key: "ENG-9".into(), how: "created".into() });
        c.loom_labels = vec!["loom".into(), "loom-board-ana".into(), "eng-1".into()];
        let mut i = as_jira(&c, "ENG-9", "In Progress");
        i.fields.labels = ["loom", "loom-board-ana", "ENG-1", "app", "P1"].map(String::from).into();
        let (actions, _) = without_notes(&plan(vec![c.clone()]), std::slice::from_ref(&i));
        let Some(Action::Edit { edit, .. }) = actions.first() else { panic!("{actions:?}") };
        assert_eq!(edit.labels_to_remove, ["loom", "loom-board-ana", "ENG-1"]);
        assert!(edit.labels_to_add.is_empty());
        i.fields.labels = ["app", "P1"].map(String::from).into();
        assert!(without_notes(&plan(vec![c]), &[i]).0.is_empty(), "once: the person's P1 stays");
    }

    #[test]
    fn writes_past_the_limit_wait() {
        let mut p = plan((1..=3).map(|n| card(&format!("ENG-{n}"), Some("In Progress"))).collect());
        p.max_writes = 2;
        let (actions, warnings) = without_notes(&p, &[]);
        assert_eq!(actions.len(), 2);
        assert!(warnings[0].contains("max_writes"), "{warnings:?}");
    }
}
