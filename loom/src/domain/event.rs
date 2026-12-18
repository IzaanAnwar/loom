//! Event types and the builder for new events. CONTRACT.md lists each type's links, data and effect.

use serde_json::{Value, json};

use super::model::Source;

pub mod ty {
    /// Declares each kind's constant and lists every one in `ALL`, so a new kind is in `ALL` the moment it exists.
    macro_rules! kinds {
        ($($(#[$doc:meta])* $name:ident = $kind:literal;)+) => {
            $($(#[$doc])* pub const $name: &str = $kind;)+

            /// Every event kind loom writes.
            pub const ALL: &[&str] = &[$($name),+];
        };
    }

    kinds! {
        SESSION_STARTED = "session.started";
        SESSION_ENDED = "session.ended";
        SESSION_ORCHESTRATOR = "session.orchestrator_claimed";
        SESSION_PROCESS = "session.process";

        RUN_STARTED = "run.started";
        RUN_QUEUED = "run.queued";
        RUN_REFUSED = "run.refused";
        RUN_BOUND = "run.bound";
        RUN_CHECK_STARTED = "run.check_started";
        RUN_CHECK_FINISHED = "run.check_finished";
        RUN_ERROR = "run.error";
        RUN_ENDED = "run.ended";
        RUN_LOST = "run.lost";
        RUN_REVIVED = "run.revived";
        /// The truth check set an item to what its facts say now (data: from and to stage and state).
        WORK_CHECKED = "work.checked";
        /// An item past its stage's normal time with no fact; its session was asked once (data: hours).
        WORK_STALE = "work.stale";
        /// A plan's management report was sent: work the plan's parent; data {status, items: {key: stage},
        /// p50, p85, likely, latest}, what the next report compares against.
        REPORT_RECORDED = "report.recorded";
        /// A completed subagent run working again after its parent resumed it.
        RUN_REOPENED = "run.reopened";
        RUN_RESUMED = "run.resumed";
        RUN_USAGE = "run.usage";
        CAPACITY_FREED = "capacity.freed";
        /// The owner changed a capacity setting (data: what, the new value, why).
        CAPACITY_SET = "capacity.set";
        /// The owner changed a runtime setting (subject: its key; data: the value, null for the default, and why).
        SETTING_SET = "setting.set";
        DOMAIN_CONFLICT = "domain.conflict";

        WORK_CREATED = "work.created";
        WORK_EDITED = "work.edited";
        WORK_MOVED = "work.moved";
        WORK_STATE_CHANGED = "work.state_changed";
        WORK_STAGE_CHANGED = "work.stage_changed";
        WORK_BLOCKED = "work.blocked";
        WORK_UNBLOCKED = "work.unblocked";
        WORK_CANCELLED = "work.cancelled";
        WORK_COMMENTED = "work.commented";
        WORK_DECOMPOSED = "work.decomposed";
        WORK_PLANNED = "work.planned";
        WORK_HANDOFF = "work.handoff";
        /// A handoff loom drafted at a compaction or a session's end for an item whose note was older than its last
        /// commit (`ops::handoff::save_draft`): kept beside the note, never as it.
        WORK_HANDOFF_DRAFT = "work.handoff_draft";
        /// `work order --after` (data `after`, null when cleared).
        WORK_ORDERED = "work.ordered";

        MSG_SENT = "msg.sent";
        MSG_RECEIVED = "msg.received";
        PIN_ADDED = "pin.added";
        PIN_REMOVED = "pin.removed";
        ARTEFACT_ADDED = "artefact.added";
        SUPERVISOR_SET = "room.supervisor_set";
        SUPERVISOR_CLEARED = "room.supervisor_cleared";

        AREA_CLAIMED = "area.claimed";
        AREA_RELEASED = "area.released";
        COMMENT_EDITED = "comment.edited";
        COMMENT_DELETED = "comment.deleted";
        COMMENT_MIRRORED = "comment.mirrored";
        COMMENT_MIRROR_FAILED = "comment.mirror_failed";

        EVIDENCE_ADDED = "evidence.added";
        /// A wrong evidence entry replaced by a new one (subject: the old id; data: by).
        EVIDENCE_SUPERSEDED = "evidence.superseded";

        DECISION_ASKED = "decision.asked";
        DECISION_ANSWERED = "decision.answered";
        DECISION_DONE = "decision.done";
        DECISION_DROPPED = "decision.dropped";
        DECISION_REVIEWED = "decision.reviewed";
        DECISION_STAGED = "decision.staged";
        /// A standing answer replaced (v13): `{answer, replaced, reason, from}`.
        DECISION_SUPERSEDED = "decision.superseded";
        /// An answer that disagreed with the standing one (v13): `{answer, standing, from}`; refused, kept as a fact.
        DECISION_CONFLICT = "decision.conflict";
        /// Another session asked the same question while it was open or just answered: it waits on this decision too.
        DECISION_JOINED = "decision.joined";
        /// A joined session told the answer (an inbox item).
        DECISION_SHARED = "decision.shared";
        /// An open question's words or context improved in place: `{what, ask, unblocks, situation?,
        /// descriptions?, handle, before}`.
        DECISION_REWORDED = "decision.reworded";
        /// A session's ask was refused as a copy of this decision: it waits on this answer, which reaches it as a
        /// message.
        DECISION_WAITING = "decision.waiting";
        /// A new ask its asker says is another question than the decisions in `data.distinct_from` (the override).
        DECISION_DISTINCT = "decision.distinct";
        /// A later answer in other words that picks no other option: kept as a note on the decision.
        DECISION_NOTED = "decision.noted";
        /// The asking agent checked a task the owner marked done: passed or failed, and what it saw.
        DECISION_CHECKED = "decision.checked";
        /// The owner asked for a plainer explanation instead of answering (`{note?}`); the ask stays open and is
        /// marked "explanation asked" until its asker rewords it in place.
        DECISION_EXPLAIN = "decision.explain_asked";
        /// The owner said they are away (questions wait for the Now page first) or back.
        OWNER_PRESENCE = "owner.presence";
        RULE_ADDED = "rule.added";
        RULE_CONFIRMED = "rule.confirmed";
        RULE_RETIRED = "rule.retired";
        /// One PR head's council result (v13), recorded when it changes.
        COUNCIL_CHECKED = "council.checked";
        /// The owner's board edit of a repo's review profile (subject: the repo key).
        REVIEW_PROFILE_SET = "review.profile_set";

        LOCK_ACQUIRED = "lock.acquired";
        LOCK_RELEASED = "lock.released";
        LOCK_RECLAIMED = "lock.reclaimed";
        /// A lease taken after waiting in its queue (subject the domain; data `waited_ms`).
        LOCK_WAITED = "lock.waited";

        PR_LINKED = "pr.linked";
        PR_OPENED = "pr.opened";
        PR_UPDATED = "pr.updated";
        PR_MERGED = "pr.merged";
        PR_CLOSED = "pr.closed";
        /// `work unlink`: the PR no longer delivers the item, and sync never links that pair again.
        PR_UNLINKED = "pr.unlinked";
        PR_LINK_PROPOSED = "pr.link_proposed";
        PR_LINK_DISMISSED = "pr.link_dismissed";
        /// The finished checks on a PR head (v11): one per head and result, so a PR keeps its CI history.
        PR_CI = "pr.ci";
        /// A commit GitHub has on a PR head (v11), whoever pushed it.
        COMMIT_SEEN = "commit.seen";

        ISSUE_CLOSED = "issue.closed";
        ISSUE_REOPENED = "issue.reopened";
        ISSUE_LINKED = "issue.linked";
        ISSUE_UNLINKED = "issue.unlinked";
        /// The owner parked untriaged issues (`refs` in data): off the Planned page until they change on GitHub.
        ISSUE_PARKED = "issue.parked";
        ISSUE_WRITTEN = "issue.written";
        ISSUE_WRITE_FAILED = "issue.write_failed";
        /// An open PR names its item's Jira card (subject the PR url; data `key`, `added`), so the GitHub for
        /// Jira app links it; `pr.jira_note_failed` when `gh` refused.
        PR_JIRA_NOTED = "pr.jira_noted";
        PR_JIRA_NOTE_FAILED = "pr.jira_note_failed";

        /// An item goes to Jira although it has no children (`jira.marked`), or no longer (`jira.unmarked`).
        JIRA_MARKED = "jira.marked";
        JIRA_UNMARKED = "jira.unmarked";
        /// The item's Jira issue (subject its key; data `board`, `how`: created, linked or adopted), and its end.
        JIRA_LINKED = "jira.linked";
        JIRA_UNLINKED = "jira.unlinked";
        /// Loom wrote the item's loom-owned fields to its Jira issue (subject its key; data `changed`, and the
        /// `labels_added` and `labels_removed`; The `status` and `summary` it wrote).
        JIRA_WRITTEN = "jira.written";
        /// Loom's settled view of a loom-owned field on the issue (subject the key; data `field`, `loom`, `jira`,
        /// `how`: agreed, respected, kept_jira or kept_loom): a change made in Jira is respected, never written back.
        JIRA_SEEN = "jira.seen";
        /// Both loom and Jira changed a field since loom last settled it (subject the key; data `field`, `loom`,
        /// `jira`, `asked`, `decision`): nothing is written until `work jira keep` or the decision answers it.
        JIRA_CONFLICT = "jira.conflict";
        /// A Jira comment named a session, which got it as a room message (subject the comment id).
        JIRA_MENTIONED = "jira.mentioned";

        /// The vault (subject the name; never a value): stored, granted to or revoked from a session, used.
        SECRET_PUT = "secret.put";
        SECRET_GRANTED = "secret.granted";
        SECRET_REVOKED = "secret.revoked";
        SECRET_USED = "secret.used";

        DEPLOY_FINISHED = "deploy.finished";
        SYNC_FAILED = "sync.failed";
        SYNC_RECOVERED = "sync.recovered";

        SESSION_NAMED = "session.named";
        /// The owner put a session to rest, and it woke (data: why).
        SESSION_RESTED = "session.rested";
        SESSION_WOKE = "session.woke";
        /// The owner set a session to work as a teammate's login (data: login; empty clears it; CER-481 review B3).
        SESSION_WORKS_AS = "session.works_as";
        /// An unanswered request escalated (subject: its M-n; data: to whom).
        MSG_ESCALATED = "msg.escalated";
        /// A request still unanswered past its reply-by, sent again once to a recipient session's inbox (subject: its
        /// M-n), which wakes it.
        MSG_CHASED = "msg.chased";
        /// A session loom can't reach, told once to the supervisor and the owner (subject: the session; data: cause).
        SESSION_UNREACHABLE = "session.unreachable";
        CLAIM_SET = "claim.set";
        CLAIM_RELEASED = "claim.released";
        HOLD_SET = "hold.set";
        HOLD_RELEASED = "hold.released";
        OVERLAP_FOUND = "overlap.found";
        /// A session or the owner settled an overlap notice (who lands first is agreed).
        OVERLAP_ACKED = "overlap.acked";

        RELEASE_RECORDED = "release.recorded";
        RELEASE_VERIFIED = "release.verified";
        RELEASE_AMENDED = "release.amended";
        /// An item a release claimed but does not carry, taken off it (`loom release unlink`).
        RELEASE_UNLINKED = "release.unlinked";
        RELEASE_MERGED = "release.merged";
        /// A `[gh.repos]` key renamed in the config; its releases now carry the new key (data `from`, `to`).
        RELEASE_KEY_RENAMED = "release.key_renamed";
        /// A release 12h without prod checks, none covering it; the room was told once (data: hours, work_ids).
        RELEASE_UNCHECKED = "release.unchecked";
        /// The owner acknowledged a merged PR that names no item (subject its URL, data `reason`).
        TRAIN_ACKED = "train.acked";
        INSTALL_RECORDED = "install.recorded";

        GRANT_GIVEN = "grant.given";
        GRANT_REVOKED = "grant.revoked";
        GRANT_USED = "grant.used";
        /// The owner added or refreshed a guest (subject its key, data `name`, `session`, `until`, `token_sha256`).
        GUEST_ADDED = "guest.added";
        /// A guest's access ended (subject its key, data `session`, `reason`: revoked or expired).
        GUEST_REVOKED = "guest.revoked";
        /// `loom doc open` showed a document in the board (subject its real path, data `kind`).
        DOC_OPENED = "doc.opened";

        TOOL_BASH = "tool.bash";
        FILE_CHANGED = "file.changed";
        GIT_COMMIT = "git.commit";
        GIT_PUSH = "git.push";
        WORKTREE_ADDED = "worktree.added";
        TEST_RAN = "test.ran";
        JOB_STARTED = "job.started";
        JOB_ENDED = "job.ended";
        SKILL_INVOKED = "skill.invoked";
        INSTRUCTIONS_LOADED = "instructions.loaded";
        INSTRUCTIONS_READ = "instructions.read";

        MISTAKE_RECORDED = "mistake.recorded";
        MISTAKE_NOTED = "mistake.noted";
        /// Loom proposed a change to itself as an item (data: key, metric, its value then), and measured it
        /// once the item shipped (data: metric, before, after, verdict).
        IMPROVE_PROPOSED = "improve.proposed";
        IMPROVE_MEASURED = "improve.measured";
        /// The owner's prompt read as a correction of the session's last tool call (subject its tool_use id;
        /// data: session, tool, the phrase that matched). A draft, never a mistake, until confirmed.
        MISTAKE_DRAFTED = "mistake.drafted";
        /// A draft confirmed (data `mistake`: the MK-n it became) or dropped (subject the MD-n).
        MISTAKE_DRAFT_CLOSED = "mistake.draft_closed";
        CLASS_CREATED = "mistake_class.created";
        CLASS_CHANGED = "mistake_class.changed";
        FINDING_ADDED = "finding.added";
        FINDING_RESOLVED = "finding.resolved";
        FLAKE_SEEN = "flake.seen";
        FLAKE_CHANGED = "flake.changed";
    }
}

/// Kinds no page shows: what a run used, the tools it called and the files it touched, locks, presence, secrets and
/// grants used, and sync's notes on what it saw. Agents write them many times a minute, so they never make an app read
/// its pages again.
const PAGE_SILENT: &[&str] = &[
    ty::RUN_USAGE,
    ty::TOOL_BASH,
    ty::FILE_CHANGED,
    ty::JOB_STARTED,
    ty::JOB_ENDED,
    ty::SKILL_INVOKED,
    ty::INSTRUCTIONS_LOADED,
    ty::INSTRUCTIONS_READ,
    ty::COMMIT_SEEN,
    ty::JIRA_SEEN,
    ty::FLAKE_SEEN,
    ty::OWNER_PRESENCE,
    ty::LOCK_ACQUIRED,
    ty::LOCK_RELEASED,
    ty::LOCK_WAITED,
    ty::LOCK_RECLAIMED,
    ty::SECRET_USED,
    ty::GRANT_USED,
    ty::DOC_OPENED,
    ty::SESSION_PROCESS,
];

/// Whether an event of this kind changes something a page shows, so an app reads its pages again. A kind loom does
/// not know refreshes them: showing a change late is worse than one read too many.
pub fn refreshes_pages(kind: &str) -> bool {
    !PAGE_SILENT.contains(&kind)
}

/// An event before it is written; `ops::emit` assigns id, ts and seq.
#[derive(Clone, Debug, PartialEq)]
pub struct NewEvent {
    pub kind: String,
    pub actor_id: String,
    pub source: Source,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    pub work_id: Option<String>,
    pub decision_id: Option<String>,
    pub subject: Option<String>,
    pub outcome: Option<String>,
    pub data: Value,
    pub notify: bool,
    pub to_session: Option<String>,
    pub dedupe: Option<String>,
}

impl NewEvent {
    pub fn new(kind: &str, actor_id: &str, source: Source) -> NewEvent {
        NewEvent {
            kind: kind.to_string(),
            actor_id: actor_id.to_string(),
            source,
            session_id: None,
            run_id: None,
            work_id: None,
            decision_id: None,
            subject: None,
            outcome: None,
            data: json!({}),
            notify: false,
            to_session: None,
            dedupe: None,
        }
    }

    pub fn session(mut self, id: Option<&str>) -> Self {
        self.session_id = id.map(str::to_string);
        self
    }

    pub fn run(mut self, id: Option<&str>) -> Self {
        self.run_id = id.map(str::to_string);
        self
    }

    pub fn work(mut self, id: Option<&str>) -> Self {
        self.work_id = id.map(str::to_string);
        self
    }

    pub fn decision(mut self, id: &str) -> Self {
        self.decision_id = Some(id.to_string());
        self
    }

    pub fn subject(mut self, s: impl Into<String>) -> Self {
        self.subject = Some(s.into());
        self
    }

    pub fn outcome(mut self, s: impl Into<String>) -> Self {
        self.outcome = Some(s.into());
        self
    }

    pub fn data(mut self, data: Value) -> Self {
        self.data = data;
        self
    }

    /// Adds `extra`'s keys to the data object.
    pub fn data_merge(mut self, extra: Value) -> Self {
        if let (Some(d), Some(x)) = (self.data.as_object_mut(), extra.as_object()) {
            d.extend(x.clone());
        }
        self
    }

    pub fn dedupe(mut self, key: impl Into<String>) -> Self {
        self.dedupe = Some(key.into());
        self
    }

    /// An owner-inbox item; `ops::emit` routes it when `to_session` is unset.
    pub fn notify(mut self, to_session: Option<&str>) -> Self {
        self.notify = true;
        self.to_session = to_session.map(str::to_string);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kind is decided here: a new kind fails this test until it is put in one list or the other.
    #[test]
    fn every_kind_either_refreshes_pages_or_is_silent() {
        use ty::*;
        let shown = [
            SESSION_STARTED,
            SESSION_ENDED,
            SESSION_ORCHESTRATOR,
            SESSION_NAMED,
            SESSION_RESTED,
            SESSION_WOKE,
            SESSION_WORKS_AS,
            SESSION_UNREACHABLE,
            RUN_STARTED,
            RUN_QUEUED,
            RUN_REFUSED,
            RUN_BOUND,
            RUN_CHECK_STARTED,
            RUN_CHECK_FINISHED,
            RUN_ERROR,
            RUN_ENDED,
            RUN_LOST,
            RUN_REVIVED,
            RUN_REOPENED,
            RUN_RESUMED,
            WORK_CHECKED,
            WORK_STALE,
            REPORT_RECORDED,
            CAPACITY_FREED,
            CAPACITY_SET,
            SETTING_SET,
            DOMAIN_CONFLICT,
            WORK_CREATED,
            WORK_EDITED,
            WORK_MOVED,
            WORK_STATE_CHANGED,
            WORK_STAGE_CHANGED,
            WORK_BLOCKED,
            WORK_UNBLOCKED,
            WORK_CANCELLED,
            WORK_COMMENTED,
            WORK_DECOMPOSED,
            WORK_PLANNED,
            WORK_HANDOFF,
            WORK_HANDOFF_DRAFT,
            WORK_ORDERED,
            MSG_SENT,
            MSG_RECEIVED,
            MSG_ESCALATED,
            MSG_CHASED,
            PIN_ADDED,
            PIN_REMOVED,
            ARTEFACT_ADDED,
            SUPERVISOR_SET,
            SUPERVISOR_CLEARED,
            AREA_CLAIMED,
            AREA_RELEASED,
            COMMENT_EDITED,
            COMMENT_DELETED,
            COMMENT_MIRRORED,
            COMMENT_MIRROR_FAILED,
            EVIDENCE_ADDED,
            EVIDENCE_SUPERSEDED,
            DECISION_ASKED,
            DECISION_ANSWERED,
            DECISION_DONE,
            DECISION_DROPPED,
            DECISION_REVIEWED,
            DECISION_STAGED,
            DECISION_SUPERSEDED,
            DECISION_CONFLICT,
            DECISION_JOINED,
            DECISION_SHARED,
            DECISION_REWORDED,
            DECISION_WAITING,
            DECISION_DISTINCT,
            DECISION_NOTED,
            DECISION_CHECKED,
            DECISION_EXPLAIN,
            RULE_ADDED,
            RULE_CONFIRMED,
            RULE_RETIRED,
            COUNCIL_CHECKED,
            REVIEW_PROFILE_SET,
            PR_LINKED,
            PR_OPENED,
            PR_UPDATED,
            PR_MERGED,
            PR_CLOSED,
            PR_UNLINKED,
            PR_LINK_PROPOSED,
            PR_LINK_DISMISSED,
            PR_CI,
            PR_JIRA_NOTED,
            PR_JIRA_NOTE_FAILED,
            ISSUE_CLOSED,
            ISSUE_REOPENED,
            ISSUE_LINKED,
            ISSUE_UNLINKED,
            ISSUE_PARKED,
            ISSUE_WRITTEN,
            ISSUE_WRITE_FAILED,
            JIRA_MARKED,
            JIRA_UNMARKED,
            JIRA_LINKED,
            JIRA_UNLINKED,
            JIRA_WRITTEN,
            JIRA_CONFLICT,
            JIRA_MENTIONED,
            SECRET_PUT,
            SECRET_GRANTED,
            SECRET_REVOKED,
            DEPLOY_FINISHED,
            SYNC_FAILED,
            SYNC_RECOVERED,
            CLAIM_SET,
            CLAIM_RELEASED,
            HOLD_SET,
            HOLD_RELEASED,
            OVERLAP_FOUND,
            OVERLAP_ACKED,
            RELEASE_RECORDED,
            RELEASE_VERIFIED,
            RELEASE_AMENDED,
            RELEASE_UNLINKED,
            RELEASE_MERGED,
            RELEASE_KEY_RENAMED,
            RELEASE_UNCHECKED,
            TRAIN_ACKED,
            INSTALL_RECORDED,
            GRANT_GIVEN,
            GRANT_REVOKED,
            GUEST_ADDED,
            GUEST_REVOKED,
            GIT_COMMIT,
            GIT_PUSH,
            WORKTREE_ADDED,
            TEST_RAN,
            MISTAKE_RECORDED,
            MISTAKE_NOTED,
            IMPROVE_PROPOSED,
            IMPROVE_MEASURED,
            MISTAKE_DRAFTED,
            MISTAKE_DRAFT_CLOSED,
            CLASS_CREATED,
            CLASS_CHANGED,
            FINDING_ADDED,
            FINDING_RESOLVED,
            FLAKE_CHANGED,
        ];
        for kind in ALL {
            let decided = usize::from(shown.contains(kind)) + usize::from(PAGE_SILENT.contains(kind));
            assert_eq!(decided, 1, "{kind} is in exactly one list");
            assert_eq!(refreshes_pages(kind), shown.contains(kind), "{kind}");
        }
        assert_eq!(shown.len() + PAGE_SILENT.len(), ALL.len(), "every listed kind is a kind loom writes");
        assert!(refreshes_pages("kind.unheard_of"), "an unknown kind refreshes pages");
    }
}
