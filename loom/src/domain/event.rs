//! Event types and the builder for new events. CONTRACT.md lists each type's links, data and effect.

use serde_json::{Value, json};

use super::model::Source;

pub mod ty {
    pub const SESSION_STARTED: &str = "session.started";
    pub const SESSION_ENDED: &str = "session.ended";
    pub const SESSION_ORCHESTRATOR: &str = "session.orchestrator_claimed";
    pub const SESSION_PROCESS: &str = "session.process";

    pub const RUN_STARTED: &str = "run.started";
    pub const RUN_QUEUED: &str = "run.queued";
    pub const RUN_REFUSED: &str = "run.refused";
    pub const RUN_BOUND: &str = "run.bound";
    pub const RUN_CHECK_STARTED: &str = "run.check_started";
    pub const RUN_CHECK_FINISHED: &str = "run.check_finished";
    pub const RUN_ERROR: &str = "run.error";
    pub const RUN_ENDED: &str = "run.ended";
    pub const RUN_LOST: &str = "run.lost";
    pub const RUN_REVIVED: &str = "run.revived";
    /// The truth check set an item to what its facts say now (data: from and to stage and state).
    pub const WORK_CHECKED: &str = "work.checked";
    /// An item past its stage's normal time with no fact; its session was asked once (data: hours).
    pub const WORK_STALE: &str = "work.stale";
    /// A plan's management report was sent: work the plan's parent; data {status, items: {key: stage},
    /// p50, p85, likely, latest}, what the next report compares against.
    pub const REPORT_RECORDED: &str = "report.recorded";
    /// A completed subagent run working again after its parent resumed it.
    pub const RUN_REOPENED: &str = "run.reopened";
    pub const RUN_RESUMED: &str = "run.resumed";
    pub const RUN_USAGE: &str = "run.usage";
    pub const CAPACITY_FREED: &str = "capacity.freed";
    /// The owner changed a capacity setting (data: what, the new value, why).
    pub const CAPACITY_SET: &str = "capacity.set";
    /// The owner changed a runtime setting (subject: its key; data: the value, null for the default, and why).
    pub const SETTING_SET: &str = "setting.set";
    pub const DOMAIN_CONFLICT: &str = "domain.conflict";

    pub const WORK_CREATED: &str = "work.created";
    pub const WORK_EDITED: &str = "work.edited";
    pub const WORK_MOVED: &str = "work.moved";
    pub const WORK_STATE_CHANGED: &str = "work.state_changed";
    pub const WORK_STAGE_CHANGED: &str = "work.stage_changed";
    pub const WORK_BLOCKED: &str = "work.blocked";
    pub const WORK_UNBLOCKED: &str = "work.unblocked";
    pub const WORK_CANCELLED: &str = "work.cancelled";
    pub const WORK_COMMENTED: &str = "work.commented";
    pub const WORK_DECOMPOSED: &str = "work.decomposed";
    pub const WORK_PLANNED: &str = "work.planned";
    pub const WORK_HANDOFF: &str = "work.handoff";
    /// A handoff loom drafted at a compaction or a session's end for an item whose note was older than its last
    /// commit (`ops::handoff::save_draft`): kept beside the note, never as it.
    pub const WORK_HANDOFF_DRAFT: &str = "work.handoff_draft";
    /// `work order --after` (data `after`, null when cleared).
    pub const WORK_ORDERED: &str = "work.ordered";
    /// `loom work rekey` (data `from`, `to`): the item's id changed; `from` stays its alias.
    pub const WORK_REKEYED: &str = "work.rekeyed";

    pub const MSG_SENT: &str = "msg.sent";
    pub const MSG_RECEIVED: &str = "msg.received";
    pub const PIN_ADDED: &str = "pin.added";
    pub const PIN_REMOVED: &str = "pin.removed";
    pub const ARTEFACT_ADDED: &str = "artefact.added";
    pub const SUPERVISOR_SET: &str = "room.supervisor_set";
    pub const SUPERVISOR_CLEARED: &str = "room.supervisor_cleared";
    /// Loom moved a session's room-map desk nearer its peers (subject the handle; data `{x, z}`).
    pub const ROOM_DESK_PLACED: &str = "room.desk_placed";
    /// The owner put a session's desk somewhere; loom never moves it (subject the handle; data `{x, z, swapped}`).
    pub const ROOM_DESK_PINNED: &str = "room.desk_pinned";
    /// The owner let loom place the desk again (subject the handle).
    pub const ROOM_DESK_UNPINNED: &str = "room.desk_unpinned";

    /// A session or subagent got its town name, once (subject the resident id; data `{kind, name, full_name,
    /// handle, role?, agent_id?}`).
    pub const RESIDENT_NAMED: &str = "resident.named";
    /// A letter's delivery moved past the hook's own states (subject `M-n`; data `{member, state, why}`).
    pub const MSG_PARKED: &str = "msg.parked";
    pub const MSG_PROXIED: &str = "msg.proxied";
    pub const MSG_RETURNED: &str = "msg.returned";
    pub const MSG_REDELIVERED: &str = "msg.redelivered";
    /// The owner made a kind of ask a standing grant (subject `L-n`; data `{kind, label, answers}`).
    pub const LAW_MADE: &str = "law.made";
    /// An agent acted under a law: the receipt (subject `L-n`; data `{kind, what}`).
    pub const LAW_USED: &str = "law.used";
    pub const LAW_REVOKED: &str = "law.revoked";
    /// A yard plot opened (subject `Y-n`; data `{repo, branch, expires_at}`).
    pub const YARD_OPENED: &str = "yard.opened";
    /// A yard plot closed (subject `Y-n`; data `{why: expired | dropped}`); its ref is archived, never deleted.
    pub const YARD_CLOSED: &str = "yard.closed";
    /// A yard plot became an item's branch (subject `Y-n`; data `{work, branch}`).
    pub const YARD_PROMOTED: &str = "yard.promoted";

    pub const AREA_CLAIMED: &str = "area.claimed";
    pub const AREA_RELEASED: &str = "area.released";
    pub const COMMENT_EDITED: &str = "comment.edited";
    pub const COMMENT_DELETED: &str = "comment.deleted";
    pub const COMMENT_MIRRORED: &str = "comment.mirrored";
    pub const COMMENT_MIRROR_FAILED: &str = "comment.mirror_failed";

    pub const EVIDENCE_ADDED: &str = "evidence.added";
    /// A wrong evidence entry replaced by a new one (subject: the old id; data: by).
    pub const EVIDENCE_SUPERSEDED: &str = "evidence.superseded";

    pub const DECISION_ASKED: &str = "decision.asked";
    pub const DECISION_ANSWERED: &str = "decision.answered";
    pub const DECISION_DONE: &str = "decision.done";
    pub const DECISION_DROPPED: &str = "decision.dropped";
    pub const DECISION_REVIEWED: &str = "decision.reviewed";
    pub const DECISION_STAGED: &str = "decision.staged";
    /// A standing answer replaced (v13): `{answer, replaced, reason, from}`.
    pub const DECISION_SUPERSEDED: &str = "decision.superseded";
    /// An answer that disagreed with the standing one (v13): `{answer, standing, from}`; refused, kept as a fact.
    pub const DECISION_CONFLICT: &str = "decision.conflict";
    /// Another session asked the same question while it was open or just answered: it waits on this decision too.
    pub const DECISION_JOINED: &str = "decision.joined";
    /// A joined session told the answer (an inbox item).
    pub const DECISION_SHARED: &str = "decision.shared";
    /// An open question's words or context improved in place: `{what, ask, unblocks, situation?,
    /// descriptions?, handle, before}`.
    pub const DECISION_REWORDED: &str = "decision.reworded";
    /// A session's ask was refused as a copy of this decision: it waits on this answer, which reaches it as a message.
    pub const DECISION_WAITING: &str = "decision.waiting";
    /// A new ask its asker says is another question than the decisions in `data.distinct_from` (the override).
    pub const DECISION_DISTINCT: &str = "decision.distinct";
    /// A later answer in other words that picks no other option: kept as a note on the decision.
    pub const DECISION_NOTED: &str = "decision.noted";
    /// The asking agent checked a task the owner marked done: passed or failed, and what it saw.
    pub const DECISION_CHECKED: &str = "decision.checked";
    /// The owner asked for a plainer explanation instead of answering (`{note?}`); the ask stays open and is
    /// marked "explanation asked" until its asker rewords it in place.
    pub const DECISION_EXPLAIN: &str = "decision.explain_asked";
    /// The owner said they are away (questions wait for the Now page first) or back.
    pub const OWNER_PRESENCE: &str = "owner.presence";
    /// An owner proof loom took (`ops::owner_proof`): a dialog it showed, or an ordinary act the unlock window let
    /// through; subject the act.
    pub const OWNER_PROOF: &str = "owner.proof";
    /// The owner turned full throttle on (`{until}`) or off (subject the `throttle.on` id).
    pub const THROTTLE_ON: &str = "throttle.on";
    pub const THROTTLE_OFF: &str = "throttle.off";
    /// loom answered an agent's non-critical ask with its recommended option (`{option, why}`), for the owner's
    /// digest (`loom decide digest`).
    pub const DECISION_AUTO: &str = "decision.auto_decided";
    pub const RULE_ADDED: &str = "rule.added";
    pub const RULE_CONFIRMED: &str = "rule.confirmed";
    pub const RULE_RETIRED: &str = "rule.retired";
    /// One PR head's council result (v13), recorded when it changes.
    pub const COUNCIL_CHECKED: &str = "council.checked";
    /// The owner's board edit of a repo's review profile (subject: the repo key).
    pub const REVIEW_PROFILE_SET: &str = "review.profile_set";

    pub const LOCK_ACQUIRED: &str = "lock.acquired";
    pub const LOCK_RELEASED: &str = "lock.released";
    pub const LOCK_RECLAIMED: &str = "lock.reclaimed";
    /// A lease taken after waiting in its queue (subject the domain; data `waited_ms`).
    pub const LOCK_WAITED: &str = "lock.waited";
    /// `loom pr prove` ran a check in a fresh export of a commit (subject `tree:<hash>`; data `local_proof::Ran`).
    pub const CHECK_RAN_LOCALLY: &str = "check.ran_locally";
    /// A merge gate passed on local proof (subject `pr:<url>`; data `local_proof::Authorized`): what the merge stood
    /// on, kept for when it lands.
    pub const MERGE_ON_LOCAL_PROOF: &str = "merge.on_local_proof";

    pub const PR_LINKED: &str = "pr.linked";
    pub const PR_OPENED: &str = "pr.opened";
    pub const PR_UPDATED: &str = "pr.updated";
    pub const PR_MERGED: &str = "pr.merged";
    pub const PR_CLOSED: &str = "pr.closed";
    /// `work unlink`: the PR no longer delivers the item, and sync never links that pair again.
    pub const PR_UNLINKED: &str = "pr.unlinked";
    pub const PR_LINK_PROPOSED: &str = "pr.link_proposed";
    pub const PR_LINK_DISMISSED: &str = "pr.link_dismissed";
    /// A merge gate closed here, closed on the team hub too (merges ask nobody); local history is unchanged.
    pub const HUB_GATE_CLOSED: &str = "hub.gate_closed";
    /// The owner handed one PR to its agent to merge once ready (subject the PR url; data `context`, `session`,
    /// `pr_id`, `proof`).
    pub const PR_HANDED_OVER: &str = "pr.handed_over";
    /// The finished checks on a PR head (v11): one per head and result, so a PR keeps its CI history.
    pub const PR_CI: &str = "pr.ci";
    /// A commit GitHub has on a PR head (v11), whoever pushed it.
    pub const COMMIT_SEEN: &str = "commit.seen";

    pub const ISSUE_CLOSED: &str = "issue.closed";
    pub const ISSUE_REOPENED: &str = "issue.reopened";
    pub const ISSUE_LINKED: &str = "issue.linked";
    pub const ISSUE_UNLINKED: &str = "issue.unlinked";
    /// The owner parked untriaged issues (`refs` in data): off the Planned page until they change on GitHub.
    pub const ISSUE_PARKED: &str = "issue.parked";
    pub const ISSUE_WRITTEN: &str = "issue.written";
    pub const ISSUE_WRITE_FAILED: &str = "issue.write_failed";
    /// An open PR names its item's Jira card (subject the PR url; data `key`, `added`), so the GitHub for
    /// Jira app links it; `pr.jira_note_failed` when `gh` refused.
    pub const PR_JIRA_NOTED: &str = "pr.jira_noted";
    pub const PR_JIRA_NOTE_FAILED: &str = "pr.jira_note_failed";

    /// An item goes to Jira although it has no children (`jira.marked`), or no longer (`jira.unmarked`).
    pub const JIRA_MARKED: &str = "jira.marked";
    pub const JIRA_UNMARKED: &str = "jira.unmarked";
    /// The item's Jira issue (subject its key; data `board`, `how`: created, linked or adopted), and its end.
    pub const JIRA_LINKED: &str = "jira.linked";
    pub const JIRA_UNLINKED: &str = "jira.unlinked";
    /// Loom wrote the item's loom-owned fields to its Jira issue (subject its key; data `changed`, and the
    /// `labels_added` and `labels_removed`; The `status` and `summary` it wrote).
    pub const JIRA_WRITTEN: &str = "jira.written";
    /// Loom's settled view of a loom-owned field on the issue (subject the key; data `field`, `loom`, `jira`,
    /// `how`: agreed, respected, kept_jira or kept_loom): a change made in Jira is respected, never written back.
    pub const JIRA_SEEN: &str = "jira.seen";
    /// Both loom and Jira changed a field since loom last settled it (subject the key; data `field`, `loom`,
    /// `jira`, `asked`, `decision`): nothing is written until `work jira keep` or the decision answers it.
    pub const JIRA_CONFLICT: &str = "jira.conflict";
    /// A Jira comment named a session, which got it as a room message (subject the comment id).
    pub const JIRA_MENTIONED: &str = "jira.mentioned";

    /// The vault (subject the name; never a value): stored, granted to or revoked from a session, used.
    pub const SECRET_PUT: &str = "secret.put";
    pub const SECRET_GRANTED: &str = "secret.granted";
    pub const SECRET_REVOKED: &str = "secret.revoked";
    pub const SECRET_USED: &str = "secret.used";

    pub const DEPLOY_FINISHED: &str = "deploy.finished";
    pub const SYNC_FAILED: &str = "sync.failed";
    pub const SYNC_RECOVERED: &str = "sync.recovered";

    pub const SESSION_NAMED: &str = "session.named";
    /// The owner put a session to rest, and it woke (data: why).
    pub const SESSION_RESTED: &str = "session.rested";
    pub const SESSION_WOKE: &str = "session.woke";
    /// A session reopened (`by`: `loom` when loom opened its tab, `resume` from its runtime): loom waits for its
    /// person's first prompt before waking it.
    pub const SESSION_REOPENED: &str = "session.reopened";
    /// A reopened session's first prompt from its person: loom may wake it again.
    pub const SESSION_PROMPTED: &str = "session.prompted";
    /// loom's tab for a session didn't open: its opening mark and its wait for its person end.
    pub const SESSION_OPEN_FAILED: &str = "session.open_failed";
    /// A session's description, by hand or by a model refresh.
    pub const SESSION_DESCRIBED: &str = "session.described";
    /// The owner set a session to work as a teammate's login (data: login; empty clears it; LOOM-481 review B3).
    pub const SESSION_WORKS_AS: &str = "session.works_as";
    /// An unanswered request escalated (subject: its M-n; data: to whom).
    pub const MSG_ESCALATED: &str = "msg.escalated";
    /// A request still unanswered past its reply-by, sent again once to a recipient session's inbox (subject: its
    /// M-n), which wakes it.
    pub const MSG_CHASED: &str = "msg.chased";
    /// A session loom can't reach, told once to the supervisor and the owner (subject: the session; data: cause,
    /// since, and `owner_notice`: the M-n of the owner's notice about it, null when the owner was not told).
    pub const SESSION_UNREACHABLE: &str = "session.unreachable";
    pub const CLAIM_SET: &str = "claim.set";
    pub const CLAIM_RELEASED: &str = "claim.released";
    /// A file reserved before it changes (subject `file:<repo>:<path>`): the holder's proposed version as git objects
    /// in its own repo (`{repo, path, renamed_to, by, branch, dir, objects, head, tree, blob, mode, work, tool_use}`),
    /// judged against every live rival in one write transaction. Pending until its tool or commit settles it
    /// (`claim.held` or `claim.cleared`).
    pub const CLAIM_TAKE: &str = "claim.take";
    /// The reserved version landed (`{take, commit}`: the `claim.take` id, and the commit git recorded it in for a
    /// commit): it holds until the holder ends or its checkout drops it.
    pub const CLAIM_HELD: &str = "claim.held";
    /// The reserved version never landed, or the holder's checkout dropped it (`{take, why}`).
    pub const CLAIM_CLEARED: &str = "claim.cleared";
    /// A change refused before it was made (subject `file:<repo>:<path>`; data `{repo, branch, path, by, reason,
    /// theirs, tool_use}`): `reason` is `conflict` (git could not merge it with a live rival's version; counted for
    /// M9), `unreadable` (git can't read a rival's version) or `busy` (loom could not judge it in time).
    pub const CLAIM_REFUSED: &str = "claim.refused";
    /// A commit an agent's command made conflicts with a live rival's reserved version (subject `file:<repo>:<path>`;
    /// data `{repo, path, commit, branch, gitdir, holder, theirs, how}`), found after the command from its worktree's
    /// HEAD reflog; the rival is told in the room. A report, never a block: the gate judges at merge.
    pub const CLAIM_CONFLICT: &str = "claim.conflict";
    /// The same, for commits no agent's open call made (the owner's terminal, a branch moved with no entry, a PR
    /// merged with no gate pass), judged late (subject `file:<repo>:<path>`; data `{repo, path, commit, branch, kind,
    /// theirs, pr}`).
    pub const CLAIM_LATE: &str = "claim.late";
    /// Commits loom reserved but could not judge here (subject `gitdir:<dir>`; data `{why, gitdir, dir, fix}`:
    /// `old_git`, `no_reflog`), once per session and worktree.
    pub const CLAIM_UNJUDGED: &str = "claim.unjudged";
    /// The claims part of the merge gate passed for a PR's head, or a merged PR's head was judged afterwards
    /// (subject: the PR; data `{pr, head, after_merge}`).
    pub const CLAIM_GATE: &str = "claim.gate";
    pub const HOLD_SET: &str = "hold.set";
    pub const HOLD_RELEASED: &str = "hold.released";
    pub const OVERLAP_FOUND: &str = "overlap.found";
    /// A session or the owner settled an overlap notice (who lands first is agreed).
    pub const OVERLAP_ACKED: &str = "overlap.acked";
    /// A wait armed (`ops::wait`; its id is `W-<seq>`; subject what it waits for; data `{trigger, deadline,
    /// detached, then}`).
    pub const WAIT_ARM: &str = "wait.arm";
    /// A wait's trigger happened (subject its W-n; data `{outcome, detail}`); a detached one's reaches its session.
    pub const WAIT_FIRE: &str = "wait.fire";
    /// A settle saw a PR wait's pinned commit as the PR's head (subject its W-n; data `{head}`), once per wait: GitHub
    /// has shown the pin, so any other head after it is a move.
    pub const WAIT_SEEN: &str = "wait.seen";
    /// A wait reached its deadline first (subject its W-n); a detached one's reaches its session.
    pub const WAIT_TIMEOUT: &str = "wait.timeout";
    pub const WAIT_CANCEL: &str = "wait.cancel";
    /// The pre-bash guard refused a polling call (subject the masked command; data `{poll}`): a model call spent
    /// before the agent armed a wait instead.
    pub const POLL_REFUSED: &str = "poll.refused";

    pub const RELEASE_RECORDED: &str = "release.recorded";
    pub const RELEASE_VERIFIED: &str = "release.verified";
    pub const RELEASE_AMENDED: &str = "release.amended";
    /// An item a release claimed but does not carry, taken off it (`loom release unlink`).
    pub const RELEASE_UNLINKED: &str = "release.unlinked";
    pub const RELEASE_MERGED: &str = "release.merged";
    /// A `[gh.repos]` key renamed in the config; its releases now carry the new key (data `from`, `to`).
    pub const RELEASE_KEY_RENAMED: &str = "release.key_renamed";
    /// A release 12h without prod checks, none covering it; the room was told once (data: hours, work_ids).
    pub const RELEASE_UNCHECKED: &str = "release.unchecked";
    /// The owner acknowledged a merged PR that names no item (subject its URL, data `reason`).
    pub const TRAIN_ACKED: &str = "train.acked";
    pub const INSTALL_RECORDED: &str = "install.recorded";

    pub const GRANT_GIVEN: &str = "grant.given";
    pub const GRANT_REVOKED: &str = "grant.revoked";
    pub const GRANT_USED: &str = "grant.used";
    /// The owner added or refreshed a guest (subject its key, data `name`, `session`, `until`, `token_sha256`).
    pub const GUEST_ADDED: &str = "guest.added";
    /// A guest's access ended (subject its key, data `session`, `reason`: revoked or expired).
    pub const GUEST_REVOKED: &str = "guest.revoked";
    /// `loom doc open` showed a document in the board (subject its real path, data `kind`).
    pub const DOC_OPENED: &str = "doc.opened";

    pub const TOOL_BASH: &str = "tool.bash";
    pub const FILE_CHANGED: &str = "file.changed";
    pub const GIT_COMMIT: &str = "git.commit";
    pub const GIT_PUSH: &str = "git.push";
    pub const WORKTREE_ADDED: &str = "worktree.added";
    pub const TEST_RAN: &str = "test.ran";
    pub const JOB_STARTED: &str = "job.started";
    pub const JOB_ENDED: &str = "job.ended";
    pub const SKILL_INVOKED: &str = "skill.invoked";
    /// A skill changed after an audit (subject its id; data `change`: update, merge, archive, restore, always_on or
    /// keep, `why`, `files`), so the next audit compares before and after it.
    pub const SKILL_CHANGED: &str = "skill.changed";
    pub const INSTRUCTIONS_LOADED: &str = "instructions.loaded";
    pub const INSTRUCTIONS_READ: &str = "instructions.read";

    pub const MISTAKE_RECORDED: &str = "mistake.recorded";
    pub const MISTAKE_NOTED: &str = "mistake.noted";
    /// Loom proposed a change to itself as an item (data: key, metric, its value then), and measured it
    /// once the item shipped (data: metric, before, after, verdict).
    pub const IMPROVE_PROPOSED: &str = "improve.proposed";
    pub const IMPROVE_MEASURED: &str = "improve.measured";
    /// The owner's prompt read as a correction of the session's last tool call (subject its tool_use id;
    /// data: session, tool, the phrase that matched). A draft, never a mistake, until confirmed.
    pub const MISTAKE_DRAFTED: &str = "mistake.drafted";
    /// A draft confirmed (data `mistake`: the MK-n it became) or dropped (subject the MD-n).
    pub const MISTAKE_DRAFT_CLOSED: &str = "mistake.draft_closed";
    pub const CLASS_CREATED: &str = "mistake_class.created";
    pub const CLASS_CHANGED: &str = "mistake_class.changed";
    pub const FINDING_ADDED: &str = "finding.added";
    pub const FINDING_RESOLVED: &str = "finding.resolved";
    pub const FLAKE_SEEN: &str = "flake.seen";
    pub const FLAKE_CHANGED: &str = "flake.changed";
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
