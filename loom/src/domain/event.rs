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
        /// A stop was pushed back for claiming a limit with nothing tried (`{agent, quotes}`).
        LIMIT_CHALLENGED = "limit.challenged";
        /// The turn after a challenged stop: each claim `proved`, `overturned` (a call on it succeeded), `stood` or
        /// `dropped`.
        LIMIT_SETTLED = "limit.settled";
        /// A limit proved real for its session and repo: `{claim, tried, evidence, repo, auto}`.
        LIMIT_PROVED = "limit.proved";
        /// A stop claimed a limit, but no transcript showed whether it was tried, so it was let through
        /// (`{agent, claims}`).
        LIMIT_UNREAD = "limit.unread";
        /// A loom guard held back or refused an agent's command (subject the guard, `machine` or `lock`; data `{why,
        /// command}`, the command masked): evidence for a limit the agent then claims.
        GUARD_HELD = "guard.held";
        /// loom itself held work back for at least a second (subject the cause: `gate` waiting for the machine,
        /// `queue` waiting for a heavy slot, `busy` retrying a busy database; data `{ms, command}`, the command
        /// masked).
        LOOM_BLOCKED = "loom.blocked";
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
        /// `loom work rekey` (data `from`, `to`): the item's id changed; `from` stays its alias.
        WORK_REKEYED = "work.rekeyed";

        MSG_SENT = "msg.sent";
        MSG_RECEIVED = "msg.received";
        PIN_ADDED = "pin.added";
        PIN_REMOVED = "pin.removed";
        ARTEFACT_ADDED = "artefact.added";
        SUPERVISOR_SET = "room.supervisor_set";
        SUPERVISOR_CLEARED = "room.supervisor_cleared";
        /// Loom moved a session's room-map desk nearer its peers (subject the handle; data `{x, z}`).
        ROOM_DESK_PLACED = "room.desk_placed";
        /// The owner put a session's desk somewhere; loom never moves it (subject the handle; data `{x, z, swapped}`).
        ROOM_DESK_PINNED = "room.desk_pinned";
        /// The owner let loom place the desk again (subject the handle).
        ROOM_DESK_UNPINNED = "room.desk_unpinned";

        /// A session or subagent got its town name, once (subject the resident id; data `{kind, name, full_name,
        /// handle, role?, agent_id?}`).
        RESIDENT_NAMED = "resident.named";
        /// The owner made a kind of ask a standing grant (subject `L-n`; data `{kind, label, answers}`).
        LAW_MADE = "law.made";
        /// An agent acted under a law: the receipt (subject `L-n`; data `{kind, what}`).
        LAW_USED = "law.used";
        LAW_REVOKED = "law.revoked";
        /// A yard plot opened (subject `Y-n`; data `{repo, branch, by, agent_id, why}`).
        YARD_OPENED = "yard.opened";
        /// A yard plot closed (subject `Y-n`; data `{branch}`); its branch stays local, never deleted.
        YARD_CLOSED = "yard.closed";
        /// The owner took a plot's idea on as an item (subject `Y-n`, the item its work; data `{branch}`).
        YARD_PROMOTED = "yard.promoted";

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
        /// A standing answer replaced: `{answer, replaced, reason, from}`.
        DECISION_SUPERSEDED = "decision.superseded";
        /// An answer that disagreed with the standing one: `{answer, standing, from}`; refused, kept as a fact.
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
        /// An owner proof loom took (`ops::owner_proof`): a dialog it showed, or an ordinary act the unlock window let
        /// through; subject the act.
        OWNER_PROOF = "owner.proof";
        /// The owner turned full throttle on (`{until}`) or off (subject the `throttle.on` id).
        THROTTLE_ON = "throttle.on";
        THROTTLE_OFF = "throttle.off";
        /// loom answered an agent's non-critical ask with its recommended option (`{option, why}`), for the owner's
        /// digest (`loom decide digest`).
        DECISION_AUTO = "decision.auto_decided";
        RULE_ADDED = "rule.added";
        RULE_CONFIRMED = "rule.confirmed";
        RULE_RETIRED = "rule.retired";
        /// One PR head's council result, recorded when it changes.
        COUNCIL_CHECKED = "council.checked";
        /// The owner's board edit of a repo's review profile (subject: the repo key).
        REVIEW_PROFILE_SET = "review.profile_set";

        LOCK_ACQUIRED = "lock.acquired";
        LOCK_RELEASED = "lock.released";
        LOCK_RECLAIMED = "lock.reclaimed";
        /// A lease taken after waiting in its queue (subject the domain; data `waited_ms`).
        LOCK_WAITED = "lock.waited";
        /// `loom pr prove` ran a check in a fresh export of a commit (subject `tree:<hash>`; data `local_proof::Ran`).
        CHECK_RAN_LOCALLY = "check.ran_locally";
        /// A merge gate passed on local proof (subject `pr:<url>`; data `local_proof::Authorized`): what the merge stood
        /// on, kept for when it lands.
        MERGE_ON_LOCAL_PROOF = "merge.on_local_proof";

        PR_LINKED = "pr.linked";
        PR_OPENED = "pr.opened";
        PR_UPDATED = "pr.updated";
        PR_MERGED = "pr.merged";
        PR_CLOSED = "pr.closed";
        /// `work unlink`: the PR no longer delivers the item, and sync never links that pair again.
        PR_UNLINKED = "pr.unlinked";
        PR_LINK_PROPOSED = "pr.link_proposed";
        PR_LINK_DISMISSED = "pr.link_dismissed";
        /// A merge gate closed here, closed on the team hub too (merges ask nobody); local history is unchanged.
        HUB_GATE_CLOSED = "hub.gate_closed";
        /// The owner handed one PR to its agent to merge once ready (subject the PR url; data `context`, `session`,
        /// `pr_id`, `proof`).
        PR_HANDED_OVER = "pr.handed_over";
        /// The finished checks on a PR head: one per head and result, so a PR keeps its CI history.
        PR_CI = "pr.ci";
        /// A commit GitHub has on a PR head, whoever pushed it.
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
        /// A session reopened (`by`: `loom` when loom opened its tab, `resume` from its runtime): loom waits for its
        /// person's first prompt before waking it.
        SESSION_REOPENED = "session.reopened";
        /// A reopened session's first prompt from its person: loom may wake it again.
        SESSION_PROMPTED = "session.prompted";
        /// loom's tab for a session didn't open: its opening mark and its wait for its person end.
        SESSION_OPEN_FAILED = "session.open_failed";
        /// A session's description, by hand or by a model refresh.
        SESSION_DESCRIBED = "session.described";
        /// The owner set a session to work as a teammate's login (data: login; empty clears it).
        SESSION_WORKS_AS = "session.works_as";
        /// An unanswered request escalated (subject: its M-n; data: to whom).
        MSG_ESCALATED = "msg.escalated";
        /// A request still unanswered past its reply-by, sent again once to a recipient session's inbox (subject: its
        /// M-n), which wakes it.
        MSG_CHASED = "msg.chased";
        /// A session loom can't reach, told once to the supervisor and the owner (subject: the session; data: cause,
        /// since, and `owner_notice`: the M-n of the owner's notice about it, null when the owner was not told).
        SESSION_UNREACHABLE = "session.unreachable";
        CLAIM_SET = "claim.set";
        CLAIM_RELEASED = "claim.released";
        /// A file reserved before it changes (subject `file:<repo>:<path>`): the holder's proposed version as git objects
        /// in its own repo (`{repo, path, renamed_to, by, branch, dir, objects, head, tree, blob, mode, work, tool_use}`),
        /// judged against every live rival in one write transaction. Pending until its tool or commit settles it
        /// (`claim.held` or `claim.cleared`).
        CLAIM_TAKE = "claim.take";
        /// The reserved version landed (`{take, commit}`: the `claim.take` id, and the commit git recorded it in for a
        /// commit): it holds until the holder ends or its checkout drops it.
        CLAIM_HELD = "claim.held";
        /// The reserved version never landed, or the holder's checkout dropped it (`{take, why}`).
        CLAIM_CLEARED = "claim.cleared";
        /// A change refused before it was made (subject `file:<repo>:<path>`; data `{repo, branch, path, by, reason,
        /// theirs, tool_use}`): `reason` is `conflict` (git could not merge it with a live rival's version; counted for
        /// M9), `unreadable` (git can't read a rival's version) or `busy` (loom could not judge it in time).
        CLAIM_REFUSED = "claim.refused";
        /// A commit an agent's command made conflicts with a live rival's reserved version (subject `file:<repo>:<path>`;
        /// data `{repo, path, commit, branch, gitdir, holder, theirs, how}`), found after the command from its worktree's
        /// HEAD reflog; the rival is told in the room. A report, never a block: the gate judges at merge.
        CLAIM_CONFLICT = "claim.conflict";
        /// The same, for commits no agent's open call made (the owner's terminal, a branch moved with no entry, a PR
        /// merged with no gate pass), judged late (subject `file:<repo>:<path>`; data `{repo, path, commit, branch, kind,
        /// theirs, pr}`).
        CLAIM_LATE = "claim.late";
        /// Commits loom reserved but could not judge here (subject `gitdir:<dir>`; data `{why, gitdir, dir, fix}`:
        /// `old_git`, `no_reflog`), once per session and worktree.
        CLAIM_UNJUDGED = "claim.unjudged";
        /// The claims part of the merge gate passed for a PR's head, or a merged PR's head was judged afterwards
        /// (subject: the PR; data `{pr, head, after_merge}`).
        CLAIM_GATE = "claim.gate";
        HOLD_SET = "hold.set";
        HOLD_RELEASED = "hold.released";
        OVERLAP_FOUND = "overlap.found";
        /// A session or the owner settled an overlap notice (who lands first is agreed).
        OVERLAP_ACKED = "overlap.acked";
        /// A wait armed (`ops::wait`; its id is `W-<seq>`; subject what it waits for; data `{trigger, deadline,
        /// detached, then}`).
        WAIT_ARM = "wait.arm";
        /// A wait's trigger happened (subject its W-n; data `{outcome, detail}`); a detached one's reaches its session.
        WAIT_FIRE = "wait.fire";
        /// A settle saw a PR wait's pinned commit as the PR's head (subject its W-n; data `{head}`), once per wait: GitHub
        /// has shown the pin, so any other head after it is a move.
        WAIT_SEEN = "wait.seen";
        /// A wait reached its deadline first (subject its W-n); a detached one's reaches its session.
        WAIT_TIMEOUT = "wait.timeout";
        WAIT_CANCEL = "wait.cancel";
        /// The pre-bash guard refused a polling call (subject the masked command; data `{poll}`): a model call spent
        /// before the agent armed a wait instead.
        POLL_REFUSED = "poll.refused";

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
        /// A skill changed after an audit (subject its id; data `change`: update, merge, archive, restore, always_on or
        /// keep, `why`, `files`), so the next audit compares before and after it.
        SKILL_CHANGED = "skill.changed";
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
/// grants used, sync's notes on what it saw, a refused poll and a wait's pin seen. Agents write them many times a
/// minute, or they change nothing a page shows, so they never make an app read its pages again.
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
    ty::POLL_REFUSED,
    ty::WAIT_SEEN,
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

    /// A silent kind is one loom writes, so a renamed or removed kind cannot stay listed; every other kind, and one
    /// never heard of, refreshes pages.
    #[test]
    fn a_silent_kind_is_one_loom_writes() {
        for kind in PAGE_SILENT {
            assert!(ty::ALL.contains(kind), "{kind} is a kind loom writes");
            assert!(!refreshes_pages(kind), "{kind}");
        }
        assert!(refreshes_pages(ty::WORK_EDITED));
        assert!(refreshes_pages(ty::CHECK_RAN_LOCALLY), "the item page's CI cell reads it");
        assert!(refreshes_pages("kind.unheard_of"), "an unknown kind refreshes pages");
    }
}
