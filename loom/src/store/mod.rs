//! Persistence. Only this module knows SQL; the rest of loom sees `Store`, `Reader` and `Tx`.
//! The traits hold no domain rules: projections and derivations live in `domain`, so a second backend
//! (libSQL) implements rows and queries only.

pub mod busy;
#[cfg(feature = "test-fault")]
#[doc(hidden)]
pub mod fault;
pub mod hub;
mod label;
pub mod readonly;
mod rollup;
pub mod search;
mod sqlite;

pub use sqlite::{SqliteStore, Viewer, stayed_busy};

use crate::clock::Ts;
use crate::domain::event::NewEvent;
use crate::domain::model::*;
use crate::error::Result;

/// The backend loom runs on.
pub type Db = SqliteStore;

pub const SCHEMA: &str = include_str!("../../schema.sql");
pub const SCHEMA_VERSION: i64 = 29;
pub use sqlite::REPLAY_KEY;

pub trait Store {
    /// One write transaction (`BEGIN IMMEDIATE`): commits on `Ok`, rolls back on `Err`.
    /// A busy database is retried with jittered backoff for up to `busy::BUDGET`; past it the write fails with
    /// `ErrorCode::Busy` (exit 75), naming the holder when its marker does.
    fn write<T>(&mut self, f: impl FnOnce(&mut dyn Tx) -> Result<T>) -> Result<T>;

    /// A consistent read snapshot.
    fn read<T>(&mut self, f: impl FnOnce(&dyn Reader) -> Result<T>) -> Result<T>;

    /// Changes whenever another connection commits (`PRAGMA data_version`); the SSE loop polls it.
    fn data_version(&mut self) -> Result<i64>;
}

#[derive(Clone, Debug, Default)]
pub struct WorkQuery {
    pub states: Vec<WorkState>,
    pub horizons: Vec<Horizon>,
    pub repo: Option<String>,
    pub area: Option<String>,
    pub parent_id: Option<String>,
    pub accountable_id: Option<String>,
    pub ids: Vec<String>,
    /// Done items only when done at or after this.
    pub done_since: Option<Ts>,
    /// Lists leave `body_md` empty.
    pub with_body: bool,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct RunQuery {
    pub work_id: Option<String>,
    pub session_id: Option<String>,
    pub parent_run_id: Option<String>,
    pub kind: Option<RunKind>,
    pub states: Vec<ExecState>,
    pub started_after: Option<Ts>,
    /// Only runs whose `last_seen_at` is before this.
    pub seen_before: Option<Ts>,
    /// Only runs whose `last_seen_at` is at or after this.
    pub seen_after: Option<Ts>,
    pub domain: Option<String>,
    pub limit: Option<usize>,
    /// Newest start first (with `limit`, the latest runs).
    pub newest_first: bool,
}

/// Holds (v15): live only (not released) unless `released` is set.
#[derive(Clone, Debug, Default)]
pub struct HoldQuery {
    pub kinds: Vec<HoldKind>,
    pub session_id: Option<String>,
    pub repo: Option<String>,
    pub released: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DecisionQuery {
    pub states: Vec<DecisionState>,
    pub work_id: Option<String>,
    pub run_id: Option<String>,
    pub gate_for: Option<GateFor>,
    pub gates_only: bool,
    pub kinds: Vec<DecisionKind>,
    /// Only decisions answered at or after this (the recent answers, not every answer ever).
    pub answered_since: Option<Ts>,
    /// Only decisions whose `unblocks` ends naming this PR url (as `ops::gate::pr_of` reads it); a
    /// superset the caller still checks with `pr_of`.
    pub unblocks_pr: Option<String>,
    /// Only decisions asked by this session.
    pub asked_by_session: Option<String>,
}

/// What the sync's PR list compares a stored PR with (`Reader::pr_marks`): its columns, not its checks.
#[derive(Clone, Debug, PartialEq)]
pub struct PrMark {
    pub url: String,
    pub repo: String,
    pub state: PrState,
    pub head_sha: Option<String>,
    pub base: Option<String>,
    pub ci: CiState,
    pub opened_at: Option<Ts>,
    pub synced_at: Ts,
    pub updated_at: Option<Ts>,
    pub mergeable: Option<String>,
    pub read_at: Option<Ts>,
    /// The newest start or finish of its stored checks.
    pub checks_at: Option<Ts>,
}

#[derive(Clone, Debug, Default)]
pub struct PrQuery {
    pub states: Vec<PrState>,
    pub work_id: Option<String>,
    pub author_id: Option<String>,
    pub awaiting: Option<PrAwaiting>,
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MistakeQuery {
    pub kinds: Vec<MistakeKind>,
    pub provenances: Vec<Provenance>,
    pub repo: Option<String>,
    pub detected_by: Option<DetectedBy>,
    pub since: Option<Ts>,
    /// Newest first, at most this many.
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct EventQuery {
    pub after_seq: Option<i64>,
    pub before_seq: Option<i64>,
    pub kinds: Vec<String>,
    pub work_id: Option<String>,
    pub run_id: Option<String>,
    pub session_id: Option<String>,
    pub decision_id: Option<String>,
    pub subject: Option<String>,
    /// Only events whose `run_id` is unset.
    pub no_run: bool,
    pub since: Option<Ts>,
    pub until: Option<Ts>,
    /// Undelivered owner-inbox items for this session.
    pub inbox_for: Option<String>,
    /// Every undelivered owner-inbox item.
    pub undelivered: bool,
    /// Inbox items routed to this session, delivered or not.
    pub to_session: Option<String>,
    /// `data.text` contains this, ignoring ASCII case.
    pub text: Option<String>,
    /// `data.reply_to` is one of these (an empty list doesn't filter).
    pub reply_to: Vec<String>,
    /// Only room messages that open a thread (a request or a hand-over) or reply to one.
    pub threaded: bool,
    /// `data.on` is one of these: the ends of waits on these kinds of trigger (an empty list doesn't filter).
    pub on: Vec<String>,
    /// The one event recorded under this dedupe key, read on the key's unique index.
    pub dedupe: Option<String>,
    /// Newest first, then `limit` (a tail); otherwise oldest first.
    pub newest_first: bool,
    pub limit: Option<usize>,
}

/// Feed rows, newest first (`at`, then `id`).
#[derive(Clone, Debug, Default)]
pub struct FeedQuery {
    /// Rows strictly older than this (`at`, `id`): the next page's cursor.
    pub before: Option<(Ts, String)>,
    /// Only rows at or after this.
    pub since: Option<Ts>,
    /// Only rows some event changed after this seq: what is new since a live client's last read.
    pub changed_after: Option<i64>,
    pub kinds: Vec<String>,
    /// Rows left out by kind and verb, as `("ci", "passed")`.
    pub except: Vec<(String, String)>,
    pub work_id: Option<String>,
    /// Only rows linked to one of these items.
    pub work_ids: Vec<String>,
    /// Only each linked item's newest row, of the `work_ids` items when some are named; a row newest for two items
    /// comes once.
    pub newest_per_work: bool,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub person: Option<String>,
    pub session_id: Option<String>,
    /// Only lines a session wrote (any session).
    pub sessioned: bool,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct IssueQuery {
    pub work_id: Option<String>,
    pub state: Option<IssueState>,
    pub refs: Vec<String>,
}

pub trait Reader {
    fn meta(&self, key: &str) -> Result<Option<String>>;
    /// Every meta row whose key starts with `prefix`, by key.
    fn meta_prefix(&self, prefix: &str) -> Result<Vec<(String, String)>>;

    fn actor(&self, id: &str) -> Result<Option<Actor>>;
    fn actor_by_gh(&self, login: &str) -> Result<Option<Actor>>;
    fn actor_by_linear(&self, linear_id: &str) -> Result<Option<Actor>>;
    fn actors(&self) -> Result<Vec<Actor>>;

    fn work(&self, id: &str) -> Result<Option<Work>>;
    fn work_by_ext(&self, source: ExtSource, ext_ref: &str) -> Result<Option<Work>>;
    fn works(&self, q: &WorkQuery) -> Result<Vec<Work>>;

    fn max_work_num(&self) -> Result<i64>;
    /// The item an id names: the id it was created with (any case of the key), else one of its labels.
    fn resolve_work_id(&self, id: &str) -> Result<Option<String>>;
    /// Every label of every moved item (`store::label`).
    fn work_labels(&self) -> Result<Vec<WorkLabel>>;
    /// The labels an item was shown with before its label now, newest first: also known as.
    fn earlier_labels(&self, work_id: &str) -> Result<Vec<String>>;
    /// The keys local items and labels carry, upper case.
    fn item_keys(&self) -> Result<Vec<String>>;
    /// The highest number under `key` that an item or an alias holds, 0 with none.
    fn max_item_number(&self, key: &str) -> Result<u64>;
    /// The item whose id or label holds number `n` under `key`, however the number is spelled (`OPS-01` holds 1).
    fn number_holder(&self, key: &str, n: i64) -> Result<Option<String>>;
    fn deps(&self, work_id: &str) -> Result<Vec<String>>;
    fn dependents(&self, work_id: &str) -> Result<Vec<String>>;
    fn work_domains(&self, work_id: &str) -> Result<Vec<String>>;
    fn proofs(&self, work_id: &str) -> Result<Vec<Proof>>;
    /// Not deleted, oldest first.
    fn comments(&self, work_id: &str) -> Result<Vec<Comment>>;
    /// Deleted ones too.
    fn comment(&self, id: &str) -> Result<Option<Comment>>;
    /// Comments waiting for `loom serve` to post them to GitHub, oldest first.
    fn pending_mirrors(&self) -> Result<Vec<Comment>>;
    /// The synced GitHub conversation of a work item, oldest first.
    fn thread(&self, work_id: &str) -> Result<Vec<GhThread>>;
    /// Every issue ref and PR URL with synced conversation.
    fn thread_parents(&self) -> Result<Vec<String>>;

    fn session(&self, id: &str) -> Result<Option<Session>>;
    /// Not ended, newest `last_seen_at` first.
    fn live_sessions(&self) -> Result<Vec<Session>>;
    /// Not ended, or seen since `since`; newest first.
    fn sessions_since(&self, since: Ts) -> Result<Vec<Session>>;

    fn run(&self, id: &str) -> Result<Option<Run>>;
    fn run_by_agent(&self, agent_id: &str) -> Result<Option<Run>>;
    fn runs(&self, q: &RunQuery) -> Result<Vec<Run>>;

    fn decision(&self, id: &str) -> Result<Option<Decision>>;
    fn decisions(&self, q: &DecisionQuery) -> Result<Vec<Decision>>;
    fn max_decision_num(&self) -> Result<i64>;

    fn evidence(&self, work_id: &str) -> Result<Vec<Evidence>>;
    fn evidence_item(&self, id: &str) -> Result<Option<Evidence>>;
    /// Every item's evidence of one kind, oldest first.
    fn evidence_of_kind(&self, kind: EvidenceKind) -> Result<Vec<Evidence>>;

    fn pr(&self, url: &str) -> Result<Option<Pr>>;
    fn prs(&self, q: &PrQuery) -> Result<Vec<Pr>>;
    /// The newest `synced_at` over all PRs: when the GitHub sync last wrote, if ever.
    fn prs_synced_at(&self) -> Result<Option<Ts>>;
    /// Every stored PR's `PrMark`.
    fn pr_marks(&self) -> Result<Vec<PrMark>>;

    fn release(&self, id: &str) -> Result<Option<Release>>;
    fn releases(&self) -> Result<Vec<Release>>;
    fn max_release_num(&self) -> Result<i64>;

    /// Without its notes.
    fn mistake(&self, id: &str) -> Result<Option<Mistake>>;
    /// Newest first, without notes.
    fn mistakes(&self, q: &MistakeQuery) -> Result<Vec<Mistake>>;
    fn max_mistake_num(&self) -> Result<i64>;
    /// Oldest first.
    fn mistake_notes(&self, id: &str) -> Result<Vec<MistakeNote>>;
    fn has_mistake_dedupe(&self, key: &str) -> Result<bool>;
    fn mistake_by_dedupe(&self, key: &str) -> Result<Option<Mistake>>;
    /// Newest first, without notes.
    fn class_members(&self, class_id: &str) -> Result<Vec<Mistake>>;
    fn mistake_class(&self, id: &str) -> Result<Option<MistakeClass>>;
    fn mistake_class_by_rule(&self, rule: &str) -> Result<Option<MistakeClass>>;
    /// Oldest first.
    fn mistake_classes(&self) -> Result<Vec<MistakeClass>>;
    fn max_class_num(&self) -> Result<i64>;
    fn finding(&self, id: &str) -> Result<Option<Finding>>;
    /// Oldest first; every PR's without one.
    fn findings(&self, pr_url: Option<&str>) -> Result<Vec<Finding>>;
    fn max_finding_num(&self) -> Result<i64>;
    /// With its hits, oldest first.
    fn flake(&self, id: &str) -> Result<Option<Flake>>;
    fn flake_by_test(&self, repo: &str, test: &str) -> Result<Option<Flake>>;
    fn flakes(&self) -> Result<Vec<Flake>>;

    fn lock(&self, domain: &str) -> Result<Option<Lock>>;
    fn locks(&self) -> Result<Vec<Lock>>;

    /// The newest sample of a window from any account.
    fn latest_usage(&self, window: &str) -> Result<Option<UsageSample>>;
    /// The newest sample of a window from one account (`""` is the unknown account).
    fn latest_usage_of(&self, window: &str, account: &str) -> Result<Option<UsageSample>>;
    /// The newest sample of a window from each account, one row per account.
    fn latest_usage_each(&self, window: &str) -> Result<Vec<UsageSample>>;
    /// A window's samples since `since`, oldest first; only `account`'s when given.
    fn usage_since(&self, window: &str, account: Option<&str>, since: Ts) -> Result<Vec<UsageSample>>;

    fn event(&self, seq: i64) -> Result<Option<Event>>;
    fn events(&self, q: &EventQuery) -> Result<Vec<Event>>;
    fn last_seq(&self) -> Result<i64>;
    /// Moves on every commit to the database, by this connection or another (a hook's delivery included).
    fn data_mark(&self) -> Result<(i64, i64)>;
    /// The seq and kind of each event after `after_seq`, oldest first, at most `limit`: what happened, never the
    /// events' data.
    fn event_kinds(&self, after_seq: i64, limit: usize) -> Result<Vec<(i64, String)>>;
    /// An event with this dedupe key exists.
    fn has_dedupe(&self, key: &str) -> Result<bool>;
    fn issue(&self, reference: &str) -> Result<Option<GhIssue>>;
    fn issues(&self, q: &IssueQuery) -> Result<Vec<GhIssue>>;
    fn issues_synced_at(&self) -> Result<Option<Ts>>;
    /// Workflow runs on `sha` in `repo` (owner/name), oldest first.
    fn deploys(&self, repo: &str, sha: &str) -> Result<Vec<Deploy>>;
    fn deploy_by_url(&self, url: &str) -> Result<Option<Deploy>>;
    fn commit_tags(&self, repo: &str, sha: &str) -> Result<Option<CommitTags>>;
    fn claim(&self, kind: ClaimKind, target: &str) -> Result<Option<Claim>>;
    /// Every claim, or one session's.
    fn claims(&self, session_id: Option<&str>) -> Result<Vec<Claim>>;
    fn issue_links(&self, work_id: Option<&str>) -> Result<Vec<IssueLink>>;
    /// Every area claim, or one session's.
    fn area_claims(&self, session_id: Option<&str>) -> Result<Vec<AreaClaim>>;
    fn resident(&self, id: &str) -> Result<Option<Resident>>;
    fn resident_by_agent(&self, agent_id: &str) -> Result<Option<Resident>>;
    fn resident_by_full_name(&self, full_name: &str) -> Result<Option<Resident>>;
    /// Every resident ever given `name` (case-insensitive), oldest first.
    fn residents_named(&self, name: &str) -> Result<Vec<Resident>>;
    /// A session's residents, oldest first.
    fn residents_of_session(&self, session_id: &str) -> Result<Vec<Resident>>;
    /// The newest residents, newest first.
    fn residents_newest(&self, limit: usize) -> Result<Vec<Resident>>;
    /// Every room-map desk, by handle.
    fn room_desks(&self) -> Result<Vec<RoomDesk>>;
    fn hold(&self, id: &str) -> Result<Option<Hold>>;
    /// Oldest first.
    fn holds(&self, q: &HoldQuery) -> Result<Vec<Hold>>;
    /// Owner rules (v19), oldest first; retired ones only when asked.
    fn rules(&self, retired: bool) -> Result<Vec<Rule>>;
    /// The `msg.received` seqs held for a name or role no live session has.
    fn mailbox(&self, name: &str) -> Result<Vec<i64>>;
    fn mailbox_names(&self) -> Result<Vec<(String, i64)>>;
    /// Whether any mail is held under a name starting with `prefix`.
    fn mail_held_under(&self, prefix: &str) -> Result<bool>;
    /// The scheduler's queue for a domain, in turn order: priority, then first come.
    fn lock_waits(&self, domain: &str) -> Result<Vec<LockWait>>;
    fn run_cache(&self, key: &str) -> Result<Option<CachedRun>>;
    /// Each work item's newest event time.
    fn work_touched(&self) -> Result<std::collections::BTreeMap<String, Ts>>;
    /// When an item's newest event of these kinds happened, read from the (work, kind) index and that event's time
    /// alone, never its data.
    fn newest_at(&self, work_id: &str, kinds: &[&str]) -> Result<Option<Ts>>;
    /// Each item's newest fact's seq (`truth::FACT_KINDS` less echoes), from the `work_activity` rollup.
    fn work_fact_seqs(&self) -> Result<std::collections::BTreeMap<String, i64>>;
    /// Each work item's newest act by an agent or a person (seq, time): no sync, import, usage, claim or
    /// derived state events.
    fn work_acted(&self) -> Result<std::collections::BTreeMap<String, (i64, Ts)>>;
    fn feed_row(&self, id: &str) -> Result<Option<FeedRow>>;
    fn feed(&self, q: &FeedQuery) -> Result<Vec<FeedRow>>;

    /// LOOM-574 rollups (`schema.sql` v22). Each run's newest event, action and event about the work, for these runs.
    fn run_activity(&self, run_ids: &[String]) -> Result<Vec<RunActivity>>;
    /// A session's undelivered room messages, per addressed agent ("" the main agent) and whether it sent them itself.
    fn inbox_counts(&self, session_id: &str) -> Result<Vec<(String, bool, i64)>>;
    /// Daily counts for one scope (`all`, `item`, `session`), from `since` (a `YYYY-MM-DD` day) on; one key's, or
    /// every key's with `key` none. Oldest day first.
    fn activity_days(&self, scope: &str, key: Option<&str>, since: &str) -> Result<Vec<ActivityDay>>;
    /// When items reached stages: every row whose first or last time is at or after `since`, or every row.
    fn stage_facts(&self, since: Option<Ts>) -> Result<Vec<StageFact>>;
    /// The seqs of events whose words match `words` (every word, the last one as a prefix), newest first.
    /// `work` narrows to one item's events inside the query, before `limit`.
    fn search_events(&self, words: &str, kinds: &[String], work: Option<&str>, limit: usize) -> Result<Vec<i64>>;
    /// How long each run of `kind` that ended in `state` and started at or after `since` took, in seconds: the
    /// columns a typical duration needs, not whole runs.
    fn run_durations(&self, kind: RunKind, state: ExecState, since: Ts) -> Result<Vec<u64>>;
    /// Every `work.stage_changed` as (item, when, from, to), oldest first: the four fields, not whole events; one
    /// item's with `work_id`.
    fn stage_changes(&self, work_id: Option<&str>) -> Result<Vec<(String, Ts, String, String)>>;
}

/// One run's rollup row (`run_activity`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunActivity {
    pub run_id: String,
    pub last_seq: i64,
    pub last_at: Option<Ts>,
    pub action_at: Option<Ts>,
    pub doing_kind: Option<String>,
    pub doing_subject: Option<String>,
}

/// One day's counts for an item, a session or the whole log (`activity_day`).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct ActivityDay {
    pub day: String,
    pub key: String,
    pub events: i64,
    pub tools: i64,
    pub tool_fails: i64,
    pub tests: i64,
    pub test_fails: i64,
    pub commits: i64,
    pub messages: i64,
}

/// When an item first and last reached a stage (`stage_fact`).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct StageFact {
    pub work_id: String,
    pub stage: String,
    pub first_at: Ts,
    pub last_at: Ts,
    pub times: i64,
}

pub trait Tx: Reader {
    /// Whether reads in this write leave out what the process's `Viewer` may not read; returns what it was. A write
    /// that derives state (a projection, a rebuild) turns it off, so derived state never depends on who wrote.
    fn set_filtered(&mut self, on: bool) -> bool;
    /// A savepoint inside this write: `rollback_to` undoes what was written since, keeping the savepoint
    /// open; `release_savepoint` ends it, keeping what was written.
    fn savepoint(&mut self, name: &str) -> Result<()>;
    fn rollback_to(&mut self, name: &str) -> Result<()>;
    fn release_savepoint(&mut self, name: &str) -> Result<()>;
    fn set_meta(&mut self, key: &str, value: &str) -> Result<()>;
    fn delete_meta(&mut self, key: &str) -> Result<()>;

    /// Appends one event. `None` when its `dedupe` key already exists (nothing is written).
    fn insert_event(&mut self, ev: &NewEvent, id: &str, ts: Ts) -> Result<Option<Event>>;
    fn set_delivered(&mut self, seqs: &[i64], session_id: &str, at: Ts) -> Result<Vec<i64>> {
        self.set_delivered_to(seqs, session_id, None, at)
    }
    /// Marks items delivered, and on a letter (`msg.received`) records whom it reached: `agent`, or its session
    /// when `None` (`delivered_to`).
    fn set_delivered_to(&mut self, seqs: &[i64], session_id: &str, agent: Option<&str>, at: Ts) -> Result<Vec<i64>>;
    fn set_inbox_target(&mut self, seq: i64, session_id: &str) -> Result<()>;

    fn upsert_actor(&mut self, a: &Actor) -> Result<()>;
    /// Moves `from`'s PRs and items to `into` and deletes `from`: two actors that are one person.
    fn merge_actor(&mut self, from: &str, into: &str) -> Result<()>;

    /// Entity and projection columns, plus the search index.
    fn insert_work(&mut self, w: &Work, num: i64) -> Result<()>;
    fn update_work(&mut self, w: &Work) -> Result<()>;
    /// Shows local item `work_id` as `label` from now on (`store::label::relabel`); nothing else changes.
    fn relabel_work(&mut self, work_id: &str, label: &str, n: i64, at: Ts) -> Result<()>;
    fn set_deps(&mut self, work_id: &str, blocked_by: &[String]) -> Result<()>;
    fn set_work_domains(&mut self, work_id: &str, domains: &[String]) -> Result<()>;
    fn add_proof(&mut self, work_id: &str, text: &str) -> Result<u32>;
    fn set_proof_evidence(&mut self, work_id: &str, n: u32, evidence_id: Option<&str>) -> Result<()>;
    fn insert_comment(&mut self, c: &Comment) -> Result<()>;
    /// Replaces the row: an edit, a delete mark or the mirror's progress.
    fn update_comment(&mut self, c: &Comment) -> Result<()>;
    fn upsert_thread(&mut self, t: &GhThread) -> Result<()>;

    fn upsert_session(&mut self, s: &Session) -> Result<()>;
    fn touch_session(&mut self, id: &str, at: Ts) -> Result<()>;
    /// Marks this session the orchestrator and clears the mark on every other.
    fn set_orchestrator(&mut self, id: &str) -> Result<()>;

    fn insert_run(&mut self, r: &Run) -> Result<()>;
    fn update_run(&mut self, r: &Run) -> Result<()>;
    fn touch_run(&mut self, id: &str, at: Ts) -> Result<()>;

    fn insert_decision(&mut self, d: &Decision, num: i64) -> Result<()>;
    fn update_decision(&mut self, d: &Decision) -> Result<()>;

    fn insert_evidence(&mut self, e: &Evidence) -> Result<()>;

    fn upsert_pr(&mut self, p: &Pr) -> Result<()>;
    /// Marks stored PRs as synced at `at`, when GitHub showed them unchanged; a row synced later stays.
    fn touch_prs(&mut self, urls: &[String], at: Ts) -> Result<()>;

    fn insert_release(&mut self, r: &Release, num: i64) -> Result<()>;
    fn update_release(&mut self, r: &Release) -> Result<()>;

    fn insert_mistake(&mut self, m: &Mistake, num: i64, dedupe: Option<&str>) -> Result<()>;
    /// Its checkable fields: kind, detected_by, fix_ref, impact_ref, outcome, class_id, caused_by, files, leak.
    fn update_mistake(&mut self, m: &Mistake) -> Result<()>;
    /// Inserts `MC-n` or updates it.
    fn put_mistake_class(&mut self, c: &MistakeClass) -> Result<()>;
    /// Inserts `F-n` or updates its outcome.
    fn put_finding(&mut self, f: &Finding) -> Result<()>;
    /// A flake without an id is new; one with an id has its status, fix and item updated.
    fn put_flake(&mut self, f: &Flake) -> Result<Flake>;
    /// False when that run is already a hit of the flake.
    fn add_flake_hit(&mut self, flake_id: &str, h: &FlakeHit) -> Result<bool>;
    fn add_mistake_note(&mut self, id: &str, note: &MistakeNote) -> Result<u32>;

    fn put_lock(&mut self, l: &Lock) -> Result<()>;
    /// Deletes the lock only while `pid` on `host` holds it.
    fn delete_lock(&mut self, domain: &str, pid: i64, host: &str) -> Result<bool>;

    fn insert_usage(&mut self, s: &UsageSample) -> Result<()>;

    /// Sets every projection column to its schema default, ahead of a replay.
    fn upsert_issue(&mut self, i: &GhIssue) -> Result<()>;
    fn upsert_deploy(&mut self, d: &Deploy) -> Result<()>;
    fn put_commit_tags(&mut self, t: &CommitTags) -> Result<()>;
    fn put_claim(&mut self, c: &Claim) -> Result<()>;
    fn delete_claim(&mut self, kind: ClaimKind, target: &str) -> Result<bool>;
    fn put_issue_link(&mut self, l: &IssueLink) -> Result<()>;
    fn delete_issue_link(&mut self, work_id: &str, reference: &str) -> Result<bool>;
    fn set_session_name(&mut self, id: &str, name: Option<&str>) -> Result<()>;
    /// Stores a new rule (empty id) or replaces one; returns it with its id.
    fn put_rule(&mut self, r: &Rule) -> Result<Rule>;
    fn hold_mail(&mut self, seq: i64, name: &str, at: Ts) -> Result<()>;
    /// Removes and returns the mail held for a name.
    fn take_mail(&mut self, name: &str) -> Result<Vec<i64>>;
    /// Drops the mail held under names starting with `prefix` before `before`.
    fn drop_mail_before(&mut self, prefix: &str, before: Ts) -> Result<usize>;
    /// Joins the queue, or refreshes a waiter's place (its first `queued_at` stays).
    fn put_lock_wait(&mut self, w: &LockWait) -> Result<()>;
    fn delete_lock_wait(&mut self, domain: &str, pid: i64, host: &str) -> Result<()>;
    fn put_run_cache(&mut self, c: &CachedRun) -> Result<()>;
    fn set_session_rest(&mut self, id: &str, since: Option<Ts>, by: Option<&str>) -> Result<()>;
    /// Marks a wrong evidence entry replaced; reads of an item's evidence skip it, the row and its event stay.
    fn supersede_evidence(&mut self, id: &str, by: &str) -> Result<bool>;
    fn set_session_account(&mut self, id: &str, account: &str) -> Result<()>;
    fn put_area_claim(&mut self, c: &AreaClaim) -> Result<()>;
    /// Stores a new hold and returns it with its id.
    fn insert_hold(&mut self, h: &Hold) -> Result<Hold>;
    /// Marks a live hold released; false when it was not live.
    fn release_hold(&mut self, id: &str, at: Ts, why: &str) -> Result<bool>;
    fn delete_area_claim(&mut self, repo: &str, glob: Option<&str>) -> Result<bool>;
    /// Stores a newly named resident (projection of `resident.named`).
    fn put_resident(&mut self, r: &Resident) -> Result<()>;
    /// Stores a room-map desk, replacing the handle's.
    fn put_room_desk(&mut self, d: &RoomDesk) -> Result<()>;
    fn delete_room_desk(&mut self, handle: &str) -> Result<bool>;
    /// Replaces the row and adds its items (an item once linked stays).
    fn put_feed(&mut self, row: &FeedRow) -> Result<()>;
    fn delete_feed(&mut self, id: &str) -> Result<()>;
    fn reset_projections(&mut self) -> Result<()>;
    /// One line per row: its key and every projection column, in key order. `rebuild` diffs it.
    fn projection_dump(&self) -> Result<Vec<String>>;
    /// Recomputes every rollup from the log; returns the events read.
    fn rebuild_rollups(&mut self) -> Result<u64>;
    /// Every rollup row as one line, in key order: a rebuild must give the same lines.
    fn rollup_dump(&self) -> Result<Vec<String>>;
    /// Compares cheap rollup counts with their sources and rebuilds when they drifted (an
    /// older binary changed rows without an event). Returns whether it rebuilt.
    fn reconcile_rollups(&mut self) -> Result<bool>;
}
