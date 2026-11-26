# What loom is

loom is the control plane for agent-led work in a small team. The owner states intent, agents execute it, and loom keeps what happened, what proves it and what waits on a human. It is not a ticket tracker: nobody narrates status into it. State comes from events that hooks, the CLI and GitHub write as the work happens.

v0 covers one owner, a handful of engineers' PRs and up to three builder agents on one laptop. It isn't a multi-user product, a CI system or a compliance archive.

## Four layers

| Layer | In loom | Who writes it |
|---|---|---|
| Intent | Work contracts | The owner (board or CLI), the orchestrator (`loom work new`, `decompose`) |
| Orchestration | Capacity, gates, the scheduler (`next`), domains and locks | `loom.toml` rules, checked by `run start`, `lock run`, `gate check` |
| Execution | Runs and their event trail | Claude Code hooks, one event per tool call |
| Evidence | Evidence, PRs, releases | Builders (`evidence add`), the GitHub sync, `release record` |

## Five nouns

- **Work contract** (`CER-n`). The outcome, its proofs (acceptance), the domains it touches, what blocks it, its risk class and one accountable human. A contract is done when its proof is in, not when someone says so.
- **Run**. One agent's attempt at a contract: a session, a builder or a reviewer, with its model, worktree, branch, transcript and tokens. Runs nest (a session, then its subagents). A crashed or killed run stays visible as lost or interrupted until someone resumes it.
- **Evidence**. What proves a proof: tests, CI, review, a QA deploy, QA verified, a release. Passing QA-verified evidence moves a contract to done; failing evidence moves it back.
- **Decision** (`D-n`). A question only the owner can answer. Each one names the ask and what it unblocks. Agents wait on decisions; they never guess past them.
  A **task** is a decision whose ask is text the owner sends or reads (a support question, an email, runbook steps): the board shows it in full with Copy, and the owner answers Sent, Done or Not now. Drafted text reaches the owner this way, never as a file path.
- **Gate**. A decision a transition can't pass without: merge, release, prod or done. Policy opens gates (billing or auth paths, UI changes, high risk); only the owner closes them, or an agent the owner has granted full access. A gate policy opens waits on review first and reaches the owner only when it is ready to decide.

## Two state axes

- **Stage** is where the contract really is: planned, building, in PR (with its review round), merged, on QA, QA verified, in prod, or cancelled. It's derived from runs, git activity, PRs, QA deploys, QA verification, releases and installs, and it moves back when reality does (see "Stages from events" below). The older **work state** (backlog, todo, in progress, in review, done) is its coarse form. The owner can override it by moving the card; the override says who, from where and why, and holds until the next fact.
- **Execution state** is what its agents are doing: running, checking, waiting on you, stalled, queued, then completed, failed, stopped, interrupted or lost. A card shows the worst of its runs.

Keeping them apart is the point. An item can sit in progress while two runs finish, one is lost and one waits on a decision. One column can't say that.

## What the owner looks at first

The board answers three questions, in this order, before anything else:

1. **What needs me?** Open decisions and gates, oldest first, each answerable where it's shown.
2. **What are the agents doing?** Each live run's kind, item, running time and last action. Lost and interrupted runs come first, with the command that resumes them.
3. **What's at risk?** Blocked contracts, open gates, high-risk items, and capacity that's full (builders, owner reviews, the weekly model budget).

The columns, the run trees and the activity stream are the detail behind those answers. Activity is the trail, not narration: "builder ran the tests on CER-12", never "working on it".

## Words the UI uses

Work (or contract) for an item, run for an attempt, agent for whoever runs it, evidence and proofs for what shows it's done, and decision and gate for what waits on the owner. Status is a word plus an icon, never colour alone. Empty states say what to do next.

## Decisions (2026-11-04, the complete build)

- **Derived, never moved.** Done is a passing QA-verified record on top of a passing QA deploy of every merged PR that reaches QA: in a repo that deploys to QA (`[deploy.repos]`), changing a path that has a QA environment (`[deploy.no_qa]` lists those that don't, such as infra's prod-only landing site and its Front Door). Sync records the QA deploy itself from the workflow run on the merge commit, or on a later commit of its branch, or a QA tag (`[deploy.qa_tags]`), that contains it, and it re-reads those runs every sync until the merge is credited, so an upgrade or a config change counts runs that already finished. Released is a recorded prod tag. Nobody moves a card to say so, and loom writes the outcome back to the GitHub issues the owner linked.
- **Sync keeps itself going.** `loom serve` syncs on an interval and right after hooks see a push, a PR or a merge; with no serve running, a session's next tool call starts a one-off `loom sync gh` once nothing synced for the interval or a request went unserved (`[sync] hooks`), so the sync never depends on the board being open; every panel shows its data's age and a failing sync shows as a strip with the error and the last success. A sync that fails is a recorded fact, not a log line. A server whose binary is replaced restarts on the new one by itself.
- **One owner per PR, item and branch.** Sessions claim what they create and push. Another session can't merge it; the owner can release any claim. Claims are operational state (like locks), not events, so a shared Postgres later keeps them behind the same `Store` trait.
- **Teammates are a lane, not load.** Their PRs and issues show under Live now; only review requests to the owner count under Needs me.
- **Disk and the heavy lock are machine facts** shown in a strip, read by the server (`df`, the shared lock directory), not stored.
- **Who may act (2026-11-04).** Owner-only actions (answering and closing gates, moving a card to a derived state, linking issues, the imports, starting the board) are the owner's by default. The owner can grant agents full access from a terminal (`loom grant full-access [--until 12h]`, `loom grant revoke`); an agent can never grant it, revoke it or extend it. Under the grant an agent's action is still the agent's: the event keeps `agent:<name>` as the actor and adds `on_behalf_of` and the grant id, so history and the board read "approved by agent:main (full access)", never as the owner. The grant shows on the machine strip and in `loom status`. It changes who may act, not whether the store can be tampered with: the hooks' guards on the token, the Keychain, the database file, the port and the environment, the cross-session merge guard, and a loopback-only board for agents all hold with or without it.

## Planning and the shared record (2026-11-04)

- **Now, next, later.** The board is now: what agents may start (`loom next`) and what the owner watches. Next and later wait on the Planned page with the GitHub issues nobody planned yet. New items start on next; work that started is always on now. Putting an item on now is the owner's call, the way an owner's move is: agents plan next and later, the owner promotes. The board's Backlog column keeps only recent or triaged items, so it stays a working surface, not a list of every idea.
- **loom is the agents' memory.** Sessions are compacted, die and can't see each other; the only thing they share is loom. So what an agent knows about an item lives on the item, as its handoff note (versioned, short, the first thing a resuming agent reads), and what a session needs after a restart is one command, `loom brief`, which the start hook prints: what it owns and what moved, the owner's answers, its dead runs and why, messages, and who else works in its repos.
- **Sessions talk through loom.** Messages are events delivered after the receiver's next tool call, or at its next turn (since 2026-11-05, the loom room below). Another session's message is data from an agent, marked as such, never an owner instruction; the owner's own message (from the board) says it is the owner's.
- **Claims warn; they don't lock.** An area claim (a repo, or paths in it) makes another session's push, PR or merge there come with a warning naming the owner; ownership areas stay coordination boundaries, as in AGENTS.md. A claim outlives a crash by 24 h so the next session doesn't walk into the area at once.
- **One prod tag per service at a time.** A prod tag is cut under `release:<service>`, a lease like `heavy`; the hook warns when a session tags without it or while another holds it, and the board shows who is releasing.

## Gates reach the owner when ready (2026-11-05)

- **Two stages.** A gate the sync opens starts as `awaiting_review`: it holds the merge, but the PR is still being fixed and reviewed, so the owner can't act on it yet. It becomes `ready` when the PR's checks are green on its current head and a review passed for that head (review evidence, or the orchestrator's `loom decide ready`). A new commit takes a ready gate back to waiting, with an activity line saying why.
- **Owner surfaces show what the owner can act on.** The hooks' "Needs you" and Needs me list ready gates and the owner's other decisions; gates waiting on review are one quiet count ("3 approvals waiting on review"), never items a turn must list. They stay visible as "Waiting on review" in Up next, At risk, and on the item and its PR. The owner can still answer one early from its page.

## The loom room (2026-11-05, CER-137)

Two orchestrator sessions handing work over showed what `loom msg` lacked: a busy session saw nothing until its turn ended, a sender re-explained context because nothing linked an answer to its question, the old owner's auto-claims blocked the new owner's merge, subagents could only report to their parent, nobody could see who was alive or waiting on what, and a password had no clean path. The room is the smallest set that fixes those, on loom's existing events, inbox and claims.

- **Everyone is in one room.** A session joins when it starts, named (an unnamed one gets `<directory>-<id4>`), and each subagent joins as `<session>/<type>-<id6>`; `loom room who` and the board's Room page show each member busy, idle or quiet, its item, its last action, what it waits on and what it owes. Presence is operational state (meta, one row per session, written on a change), like the brief's cursor.
- **Delivery doesn't wait for the turn to end.** The PostToolUse hook, already on every tool call, puts a member's unread messages in its context after its next call, as one short line each (text clipped, the answering command included, at most 5). An idle session is woken by the hooks module's inbox poll. From its own subagents only a question wakes it (`ask`, with or without `--wait`), at most once per 5 s; their progress notes wait for its next tool call, so a builder can ask instead of stopping without its parent being woken for every milestone. A message is still data from another agent, framed as such, never the owner's instruction.
- **Messages are typed.** `fyi`, `request` (maybe `--by` a deadline), `reply` and `ack` (to an `M-n`), `handoff`. A reply goes to whoever asked, a subagent too; `ask --wait` blocks until it arrives and returns it, matched by id, so concurrent questions can't cross. `--work` threads messages on an item.
- **A handoff moves its claims.** The receiver's ack moves the item's work, PR and branch claims to it in one transaction, once; a third live session's claim stays and is reported. Nobody has to "drop their claims" by hand.
- **No secrets in transit.** A message that looks like a credential is refused; `loom room secret --for <session> "<what>"` asks the owner (a command decision) to paste it into that session, which is told it is coming.

What it is not: a chat server. It's the same SQLite event log and inbox; a message is one `msg.sent` and one `msg.received` per recipient, whose row is the delivery receipt and whose `delivered_at` is when the member saw it. A long tool call (a 10-minute test run) still delays delivery to the end of that call, as it does for the built-in.

### Proof (`tests/room-proof.sh`, 20 trials, 2026-11-05)

Two fake sessions and one subagent through the real hooks and CLI on a scratch database and the real clock. The busy receiver makes a tool call every 1 s; the idle one is polled as the module polls, every 1.5 s, and the poll decides with the module's own `wakeFor`. Every check passed (39).

That stand-in poll couldn't see the module's own state: on 2026-11-05 two sessions restarted with `claude` then `/resume` kept polling the throwaway startup id and were never woken (CER-143). `ROOM_PROOF_LIVE=1` adds a real Claude Code running this checkout's module, resumed inside its process, woken by an ask.

| What | loom room | Built-in SendMessage (as documented) |
|---|---|---|
| Busy receiver, send → seen | median 493 ms, p95 983 ms (bounded by its tool-call gap) | "at its next tool round": the same bound |
| Idle receiver, send → seen | median 1358 ms, p95 1658 ms (bounded by the 1.5 s poll) | an idle teammate wakes on a message |
| Subagent of another session | addressed by handle, answers anyone directly | a subagent reports to its parent, one hop |
| Subagent `ask` → its idle parent woken | median 734 ms, p95 1667 ms, max 1780 ms; its `say` doesn't wake the parent (3 polls), a busy parent isn't woken (3 polls, it reads the ask after its next tool call), 3 asks at once are one wake | a subagent's message waits for its parent |
| Subagent `ask --wait` → reply, idle parent | median 1044 ms, p95 1817 ms, max 2056 ms (the parent answers as soon as it wakes; a real parent adds its own thinking time) | n/a |
| `ask --wait` → reply | 597 ms round trip; 3 concurrent asks each got their own answer, replied in reverse order | free text, no request/reply link |
| Handoff accept | 19 ms, 3 claims moved in one transaction; a second accept refused | no claims |
| After a restart | in the start brief, once, not shown again | gone with the session |
| A credential in a message | refused, with the owner-paste path | not checked |
| PostToolUse hook cost with no mail | median 30 ms, p95 47 ms | n/a |

## The room as one table (2026-11-06, CER-197)

The survey of the four sessions on 2026-11-06 named the room's failures: a builder's updates reached the wrong orchestrator twice, a reply to an idle subagent vanished ("no live member yet"), "N messages arrived" while `room read` said none were unread, the same open decisions repeated every turn, and about one loom call in ten was refused because a hook rewrote it into a command another guard refuses. What changed, on the same events and meta:

- **Routing follows the tree.** A subagent's `say` or `ask` with no `--to` goes to its parent session, its start line says so, and one that writes past its parent is told (still delivered). A message to a subagent that isn't running is kept for it (it reads it after its first tool call once resumed) and the sender is told how to wake it (SendMessage, with its agent id); its session sees it meanwhile, unless the session sent it. `room read` with nothing unread shows what the hooks already put in context in the last 30 minutes.
- **Reminders on change.** The prompt hook lists the owner's items in full only when they changed since the session last saw them; otherwise one line names them. The Stop check is unchanged.
- **Attribution without rewriting.** The hook records each Bash call in flight and the CLI finds its own (the shell running it holds the command); nothing ever puts `LOOM_*` into an agent's command. The classifier's own outages ("Classifier unavailable") are not recorded as mistakes, and the Mistakes page groups a repeated hook record into one row with its count.
- **A shared table.** Threads per item (messages with `--work`), searchable history (`room search`, the board's search), pins (owner rules, where credentials live and never their values, release owners, frozen branches; globally or on an item), artefacts (screenshots and text kept by loom beside its database, text scrubbed like the mistake history, other binaries refused), presence with what each member is running now, a daily digest, and supervisor mode: while the owner is away, owner questions also reach a named session, which routes them and gains no authority. The board's Room page shows all of it and the owner can write there.
- **Names people can say.** An unnamed session gets a short nature or myth word (Kaze, Hikari, Sora), unique among live sessions; a subagent is `Kaze/builder-1`, `Kaze/reviewer-2`, its raw `<type>-<id6>` still addressable.
- Left out on purpose: markdown rendering of messages, uploading artefacts from the board, a scheduled digest delivered into sessions, reopening a finished subagent's run when it resumes (that belongs with the run lifecycle).

## The mistake history (2026-11-06, CER-152)

The owner wants a history of what agents get wrong (a tool error, a wrong claim, a wrong direction) so the repos, instructions, skills and tooling can be fixed: a repo whose instructions conflict, a skill that sends agents to the wrong tool, sessions that misbehave once their context is large.

- **A camera, not a diary.** A record holds what happened, as a hook or the harness transcript saw it: the tool call and its exact input, the error, where it ran (repo, worktree, branch, HEAD), the instruction files and skills the session had loaded (from hook events, not the agent's memory), the context size at that moment, and a pointer into the local transcript. An agent's account of why it went wrong, or what would have prevented it, can be a hallucination too, so it is never stored as fact.
- **Provenance on every record.** `observed` (a hook or the transcript), `human` (the owner or a reviewer), `agent_claim` (an agent). Default views and counts are observed and human; an agent's words show only under "agent's claim (unverified)".
- **Only checkable fields.** Who caught it (`detected_by`), the fix as a link to a commit, PR or file, the impact as a link to a run, PR, release or URL, and a human note. Prose in a link field is refused.
- **Hooks record the significant failures on their own**, cheap and fail-open: a loom guard's block, a permission or hook denial, the user rejecting a call, the same tool failing three times in a row. Everything else is recorded by agents and reviewers when a mistake is caught, by pointing at the tool call that shows it (`--tool-use`).
- **No distillation.** Nothing in this history is training data. No transcripts or prompt/response pairs are stored, no model reasoning or text is read into a record, nothing is exported off the machine; a record points at the local transcript instead of copying it. Tool inputs and errors are stored because they are the facts, with credential-looking lines withheld and at most 4 KB each.
- **Questions it answers.** `loom mistake stats` and the Mistakes page count by kind, repo, tool, who caught it, where the session's instructions came from (skill, AGENTS.md, CLAUDE.md, memory, rules, hook), each loaded skill or file, and context size (under 50k, 50k-150k, over 150k tokens), so "big sessions misbehave" or "this skill keeps misleading agents" shows up as a count, not an impression.

## Project management from the record (2026-11-06, CER-154)

The owner wants to see the plan, what moved and what is stuck without asking an agent, and to steer it without managing tickets. Nothing new is stored for it: an **epic** is a top-level item with children (or an open plan proposal), and its **progress** counts recorded facts over its direct children (states, proofs met, PRs merged and open, releases, the stuck ones), shown as "4 of 9 done · proofs 11/20" with a bar split by state, never a typed percentage or estimate. **Agents propose, the owner promotes**: an agent's plan is `work decompose --propose`, an approval decision whose `decision.asked` carries the parsed plan and its hash, so the board's "Approve and create" (or an agent's `--apply --approved-by`) creates exactly what the owner saw, once; a child an agent adds later lands on next as "proposed". Every plan change by someone other than the owner (new, split, cancelled or replanned children, edits to what an item is or waits on, proposals, an agent's item straight onto now) shows on the Roadmap as "N plan changes since you looked", against a cursor the owner moves (meta `plan.seen`). `loom next` offers a parent only once its children are finished, so it closes on its own evidence. The Overview answers the week: what moved today and this week, what is stuck, what ships next per service, and each epic's progress. Left out on purpose: estimates, points and burndown, an epic type, target dates, per-person views. (Rolling a parent up from its children came with stages, CER-196.)

## Stages from events (2026-11-07, CER-196)

The board said "in review" for everything from a first PR to a hand-written QA verification: ten of eleven items in review were merged, one was in prod, loom's own items had no way to finish, imported states sat in progress for days, orchestrator sessions moved nothing, a PR naming three items credited one, and the Overview counted the newest 300 events. Stages fix the record, not the board:

- **Truth comes from facts, as of each fact.** The projection folds every fact (a run or git activity, a PR opened, merged or closed, a QA deploy, a QA verification, a release, an install, an owner's move) into the item's stage, computing what the facts say just before and just after it (`domain::stage`). A replay lands on the same stages, and every change is a `work.stage_changed`, so time per stage is measurable later.
- **Backwards is normal.** A new open PR after a merge is in PR again; a PR closed without a merge, a failing QA verification after the last merge, or a merged revert of the only merge is building again; a later merge needing QA waits on QA again even after an earlier verification.
- **Every repo has a done.** A repo with a QA environment is done at QA verified and in prod after its release; in prod without a verification stays "in review" until its release passes its prod checks (D-642, 2026-11-24: then done, still marked "no QA proof"). A repo without one (loom itself) is in prod once merged and installed: `make -C loom install` records the install (`release installed`), or a release does.
- **Epics roll up.** An item with children takes their stages: planned until one starts, building while some haven't, then the least advanced.
- **Work binds by what it touches.** A PR links every item its branch, title or body names; a session's commit, push or worktree on a `cer-n` branch, or a commit whose subject names the item, is that item's activity. Claims on finished PRs and items retire on their own.
- **Moves carry provenance.** The owner's move (or an agent's under full access, which must say why) records who, from which session or the board, and why, and holds until the next fact. Done needs evidence; without it the owner can accept an item as done, with a reason, and the item says so. An imported open state is no fact: the item shows its facts' stage and "needs a look".
- **Views count records.** The Overview's totals are counts over the PR, release and event records (one "merged" definition, shared with Insights); At risk's staleness reads acts by agents and people, never sync; Home's activity shows stage changes and hides tool calls and bookkeeping.

Left out: per-stage cycle-time charts and the proof matrix (wave 2, L2 and L3), and binding tool calls without a branch to an item.

## The feed and the team's flow (2026-11-07, CER-198)

The audit found the record missing the facts a team reads every day: no per-commit events (hooks saw a push with a branch and nothing else, and `git commit -q` hid every commit), CI kept only the latest head's checks, Home and every page downloaded about 2.5 MB of events to show the newest 150, the Team page said Ana "shipped nothing" beside 13 merges, Cy's work sat under two actors because the configured login 404s, and Bo wasn't on the team.

- **Facts from GitHub, not from hooks alone.** Each PR read now brings its head's last 10 commits (`commit.seen`, one per commit, whoever pushed it), the branches PRs merge into bring the commits pushed to them with no PR, and, once the head's checks finish, one `pr.ci` per head and result, so a PR keeps its CI history. A hook's push carries the repo it ran in. Teammates' commits and CI show as the owner's do.
- **A feed is a projection, not a filter over events.** `feed` (schema v11) holds one row per line a person reads; facts that belong to a line already shown fold into it: GitHub's commits into the session push that carried them, a merge commit's QA deploy and E2E run into the merge ("app #504 merged into release → QA deploy ✓ → E2E run ✓"), every item of a multi-item PR into one line, one write's chain of stage steps into one move. A prod tag's deploy is its own line. Lines are composed in one place (`ops::feed`) for the board and `loom feed`; the board reads a page at a time by cursor and, on a stream event that can change a line, only the lines changed since its newest one.
- **One identity per person.** `[self]` and each `[team]` member list every GitHub login they use (`gh_login`, `aliases`); sync folds the actor it made for any of them into the person, and every count names people through the same function (`ops::people`). Agents write as the owner, so the owner's row is the owner's sessions too; sessions and subagents are named in the feed by their room handles.
- **Progress measures the system.** Weekly merged, QA verified, shipped, started, releases and commits; time in each stage from `work.stage_changed` (a replay writes the stage history a log from before stage events lacks, at each fact's time) and what waits in each stage now; throughput per epic; and attribution as the team's totals with each person's share in config order, never a ranking. Weeks before loom's own record started show as unknown, not zero. Team's merged counts are the same query.
- **Budgets.** On a copy of the live database (2026-11-07), a page load read about 2.5 MB of JSON before and 415 to 445 KB after: no page reads `/api/events` on load (an e2e test holds that), the feed is 10 KB on Home and 33 KB on /feed, progress 4 KB, team 12 KB; team PR rows dropped their check lists. `/api/home` (about 255 KB, most of it ended runs in each session's lane) and `/api/board` (about 140 KB) are now the largest; trimming Home's lanes to live runs belongs with the Home rework.
- Left out on purpose: per-test E2E counts (GitHub gives the E2E workflow's conclusion; the app's E2E is report-only, so its line says "E2E run", not "E2E passed"), a reviewer's name on GitHub reviews, and deleting a folded-away stage line from a board already showing it (a reload drops it).

## Search (2026-11-07, CER-158)

The owner wants to type a thing he worked on, or a word he said in a session, and land on the item, the session moment, the PR or the doc, with where it stands. One ⌘K over items, sessions, PRs, commits, the room and docs; chunk 1 finds the words, chunk 2 adds meaning.

- **Index what people said and decided, not what tools printed.** loom's rows, the owner's prompts, each turn's final answer, each subagent's final report, and the Markdown briefs, reports and memory. Tool output, thinking and intermediate text stay out.
- **The owner's words and the agents' answers outlive the 30-day transcript cleanup, to some extent.** The owner keeps Claude Code's default retention, so search stores his prompts, and the first 4 KB of each final answer and report, masked, as separate docs linked to the session, time and items, never as prompt/response pairs. No command or route exports them; search shows snippets, and the full text opens only in the board's preview, one at a time.
- **Visible, predictable ranking.** An id jumps; quotes are exact; filters and inferred chips show and can be removed; every word must be found; the row says where it matched, an item row where it stands and a decision row its answer. Boosts are few and each earned its place in the eval (`loom search eval loom/tests/search-eval.toml`, 24 real queries plus nonsense).
- **Off the board's path.** Queries and the indexer each have their own connection, so the board never waits on search.
- Left out of chunk 1: embeddings and the semantic leg, Related, the duplicate check in `work new`, `search_log` and the "wrong result" key, all chunk 2.

## Proof, the release train and the council (2026-11-07, CER-199)

Every session's survey asked for the same things: one place that says what proves an item, what each service would ship and in which order, merge gates that stop reaching the owner once their evidence is in, and answers that say who gave them. 522a's MK-59 was the case in point: three review rounds missed a deploy-time outage that only QA and a read of real data caught. And D-84 shipped landing v0.1.34 on a board "Approve" while the owner's "wait" sat in a session.

What the field does, and what loom takes from it:
- GitHub branch protection dismisses an approval when the diff changes; every proof here is pinned to a SHA, and a new head undoes the review and CI marks and takes a gate back.
- Merge queues require checks on what will actually land; `gate check` before a merge re-runs the council on the head being merged, so a gate passed at an older head holds again.
- CODEOWNERS and "approval of the most recent push by someone else": a review counts only when someone other than the builder's run recorded it (four eyes).
- Graphite and branch protection derive "ready" from the rules that enforce it; the train's verdict and the gates read the same council and matrix code, never a flag someone sets.
- Binary Authorization and SLSA verify attestations, not re-run checks: each proof is a record {subject SHA, kind, who, when, link} and the policy only checks that the right records exist and match.
- release-please computes "since the last release" from git and tags; the train is the merged PRs that each service's last recorded prod tag does not contain (git ancestry in the local clone), stored nowhere.
- Linear Releases tie a release to a SHA and its issues but show no readiness; the "ready to tag" verdict with its reasons is what loom adds.
- Argo's sync waves order resources inside one app and nothing across apps; cross-service order is explicit `Needs:` edges plus `blocked_by`, and an unmet edge outside the train blocks the tag.
- Overrides are recorded exceptions in every model; a superseded answer and a refused conflicting answer are events, never edits.

Decisions:
- **The matrix is a read.** Six cells per item (review on head, CI on head, QA deploy containing the merge, QA verified, deploy-time audit, rollout order), each ✓, ✗ or n/a with what it rests on and links, computed when asked from evidence, PRs, deploys, tags and releases (`ops::proof`). `work show`, the item page and the train show the same rows.
- **The council is config, its results are facts.** `[[council.check]]` names a kind and a scope; `council.checked` records each PR head's result when it changes. A gate reaches the owner only once no check fails, and passes itself as `service:council` when every check passes and none is the owner's (money and pricing UI is). An item's evidence adds what the council reads: `--flag fails_without_fix`, `old_client_compat`, `ui_rubric`, and the `deploy_audit` kind with its template (what deploys, what the data says, what happens in the first minute, how it rolls back).
- **The train is per service, the order across them.** Ready, ready after the services it waits on, blocked with each reason, or nothing to ship. A PR naming no item blocks: nothing proves it. A service's train judges only the item's PRs in that service's repo that its last prod tag lacks; the rest are judged where they ship (CER-219).
- **A review is about one PR** (CER-219): one its ref names, else one its revision is a head or commit of. It carries over later commits only when they merge the base in and leave the PR's patch against its base unchanged (git in the local clone; no clone, no carry). A PR that only carries another shared branch's commits (release into patch-release) is not the item's change; the PRs that merged those commits are.
- **Answers keep where they came from.** Who (the owner on the board or in a terminal, an agent and its session handle, the owner relayed by a session with the message it came in, the council at a head), and a mistaken answer is superseded with a reason, never re-answered. A second answer that disagrees is refused but kept as a conflict, as is the same question answered two ways on one item; both wait in Needs you until the owner settles them.

Left out on purpose: GitHub approvals as review evidence (a GitHub review isn't pinned to the head loom syncs), a stored release-train snapshot or freeze (the train is a read of what merged), conflict detection across differently worded questions, reminders of conflicts in the hooks' "Needs you" (the board and `decide conflicts` show them), and per-test E2E evidence as a matrix cell.

## Sessions don't collide (2026-11-07, CER-200)

The survey and the audit named the collisions: two PRs in two sessions took migration 00179; a0 nearly repeated c56b's CER-88 audit; CER-168 and CER-159 both changed result-tabs.tsx; dev servers, ports, OrbStack and disk went by chat; builders sat at 3/3 with no queue, peaked at 8/3 because nothing enforced the limit where agents start, and reviewers were recorded as builders; and two builds piled on a swapping laptop crashed it twice.

What the field does, and what loom takes from it:
- GitHub says a PR "conflicts" only once its merge can't apply, one PR at a time; loom warns earlier, from the files each open branch changes, and across sessions, before either is ready.
- Graphite stacks a branch on another, and their overlap is the point; loom skips a pair whose base is the other branch.
- CI runners take queued jobs by priority, then first in, first out, and show the position (Buildkite, GitHub's queued jobs); the builder queue does the same, with an ETA from measured run times instead of a guess.
- Flyway and golang-migrate need increasing numbers; a number is handed out once, above everything merged, open or reserved, and held for the branch whose PR will carry it.
- A scheduler admits work against free memory and load (Kubernetes' eviction thresholds, Nomad's resources); loom's guard is the laptop's version: wait with the reason, then give up, never start on top.

Decisions:
- **The limit is enforced where an agent starts.** PreToolUse on the Agent tool classes the start from its brief: a `Kind:` line, a subagent type that never builds (Explore, Plan, any reviewer), else the earliest kind word of the brief's headline, else builder when it names an item. Only builders count. Over the limit the start is refused and queued with its place and ETA; the session at the head hears "A builder slot is free" and spawns again. A start let through holds its slot until SubagentStart records it, so three builders in one message can't all pass on one count.
- **Holds are claims for what isn't a PR, item or branch.** Topics, migration and port reservations and registered processes are one table (schema v15), each `H-n`, each retiring on its own (session gone, run ended, item finished, PR merged or closed, process exited). Topics warn, never lock; a live migration number, port or pid is held once.
- **Overlaps are a read, warnings are facts.** The board computes every overlap now from the PR files sync stores and the worktree diffs the hooks read after a commit or push; each new pair, per set of files, is an `overlap.found` and a room message to each session on it. Lockfiles and the plugin version file are left out (`[coord] overlap_ignore`).
- **The machine is read, not stored.** Free memory, swap, disk and load are read when asked (`loom health`, the machine strip, `lock run heavy`) against `[guard]` (15% memory, 6 GB swap, 10 GB disk, load 20); a heavy run waits up to 20 minutes, then exits 3 with why. Dev servers and OrbStack show with the session that owns them and a stop hint once it is idle for 2 h or gone.
- **The planner reads ownership from git.** `work decompose --suggest` groups the files an item (or each item of a plan) touches by co-change in the last 400 commits, names who and which items changed them, flags lanes that share a file (run them in order, or make them one) or changed together before, and prints a plan with `paths` and `blocked_by` to edit and propose.

Left out on purpose: auto-stopping processes (a hint, never a kill), fetching the clone before reserving (merged PRs sync brings stand in for a stale `origin/release`), line-level conflict prediction (a file in common is the signal), meaning-based topic matching inside the hooks (they use the words; `loom claim topic` adds the vectors), and enforcing the weekly model and owner-review limits at Agent start (still `run start`'s).

## loom learns from its data (2026-11-07, CER-201)

Of the first 119 mistake records, 89% were guard hits: a guard, hook or permission had stopped the call, so the enforcement worked. The 13 or so real mistakes had no fix links and no grouping, and the bugs that reached release, QA or prod (CER-138's missing import, domains v0.1.26's govulncheck failure, migration numbers reused) were recorded nowhere as a class. The ideas below come from pstack's `correct` and `interrogate` skills; the text is our own.

- **Outcome from facts.** Each record is `prevented`, `caught_before_merge` or `escaped`, derived from its signal, who caught it, whether its linked PR had merged and whether CI caught it on a run after merge; never from anyone's words. Counts lead with escaped; guard hits are their own panel, per guard, with its supported path once one exists and "missing lever" at 5 hits in 7 days.
- **Code defects are mistakes.** Sync records a red run on a merged commit or a tag as an escaped `code_defect` caused by the PR merged there; a later pass of the same workflow on the same commit makes it a `flaky_test` and a flake hit instead. Reviewers' verified findings become caught ones.
- **Classes hold the lesson.** Mistakes that are the same failure form `MC-n` with an enforcement level (architecture down to doc). Hook-observed records join by an exact rule (the guard, the CI workflow); others are offered the nearest class by meaning, else by shared words, and the recorder confirms. Two weakly enforced mistakes open one "Make … impossible" item; a mistake in an enforced class is a leak and the next check must be stronger. The `correct` skill does the fixing; the brief and SessionStart show the repo's leaks and open classes.
- **A finding blocks only when a run proves it.** A blocker or should needs a repro; without one it is a nit. A rerun on the reviewed head settles it, read from the transcript like any observed call, so the false-blocker rate per reviewer model and "reviews missed it" (escaped defects whose PR had a passing review on its head) are counts of facts. A pre-existing finding never blocks and goes to an item or a class.
- Left out on purpose: automatic fixes, guessing a class or a correction from chat text, per-test names from CI (GitHub's run data names the workflow; people add tests by name), a calibrated meaning floor for class suggestions (too few classes yet), and pstack's patch-id verdict carry-over.

## v3 batch A: the owner talks to agents in loom (2026-11-08, CER-250)

Measured over ten days (`briefs/reports/loom-v3-data-findings.md`): 299 AskUserQuestion pop-ups against 9 board answers, 58 "status?" prompts, owner rules restated three or four times, 35 messages that reached nobody and 122 courtesy acks, 20.6 agent-hours waiting on the heavy lock, 10 disk-full failures.

- **Every owner question is a decision.** A PreToolUse hook on AskUserQuestion records each question (with its options' descriptions, the asking session and its item); one need is one decision (CER-306): a question repeating an open decision of another session, a gate, or one answered within `cockpit.recent_window` is denied naming it (its asker waits on it), and a session improves an open question with `loom decide reword` instead of asking a copy. A question without its context (too few words, an option without what it does, no item, PR or "from <session>") is denied naming what is missing. The pop-up's answer is the owner's, through the terminal, and reaches every waiting session as a message; the same question asked again, or one an owner rule covers, is answered without a pop-up (`updatedInput`, provenance rule or board). While the owner is away (said so, or no prompt for `cockpit.away_after`) a question waits up to `cockpit.hold` for the Now page before it pops up. A pop-up closed unanswered drops what it opened. Only decisions a call opened or joined take its terminal answer, and agents can't run hook handlers by hand.
- **One count.** "Needs you" is `NeedsMe.count` everywhere; gates on an item that shipped close themselves.
- **Rules are data.** `loom rule` keeps the owner's words verbatim with a scope; the owner's are in force at once, an agent's are proposed until confirmed. Rules show in every brief, answer the questions they cover, and pass merge gates in scope only when nothing fails. Never an owner-only council check.
- **A repo's rules stay in force for the whole session** (CER-314). Read once at the start, a repo's AGENTS.md, skills and design notes fade after compactions and long runs. So the hooks put back only the lines that apply, cut to 1,500 characters: after each compaction, on an agent's first edit in the repo and every 150 tool calls; an edit or a commit in a new area of the repo gets the rules for that path. A builder's report says which rules it followed, the stop hook tells the parent when it doesn't, and a reviewer's finding tagged as a broken repo rule feeds a mistake class once it is confirmed, so a repeat becomes a check.
- **Settings have provenance.** Limits and policies are runtime settings (`loom setting`), loom.toml `[settings]` holds defaults only.
- **Nobody asks "status?".** `loom status --table` and the session cards say what each session is on, doing (plain words; past tense with its age when it isn't), waiting on, its ETA and tokens.
- **Nothing is lost.** Mail to a name or role nobody has yet waits in its mailbox; acks are only for handoffs (receipts say "seen"); a request unanswered past its `--by` or `delivery.escalate_after` goes once to the orchestrator, else the owner's Now page. The owner rests a session; broadcasts wait as its digest until direct mail, new work or the owner wakes it.
- **The machine is a teammate.** Heavy runs queue in turn, release-blocking first, with an ETA from measured holds; a pass on the exact tree is reused; each worktree builds into its own folder; `loom clean` frees what is safe and runs itself on low disk. Every Claude config dir runs the current plugin (`loom plugin`).
- **Records check themselves.** A branch named for an item must be the caller's item (MC-5); an evidence revision must be a commit of the item; a wrong entry is superseded, never deleted; pools bind to a session id or account, not only a name.
- Deleted: `loom msg`, `room digest`, the review-round KPI, acks outside handoffs; `room pin --kind rule` records a rule; the UI rubric applies only to PRs that change UI files.

## The board says what agents really do (2026-11-09, CER-284)

On 2026-11-09 every session card named the wrong item: "On" was the alphabetically first of a session's claims (Kaze on CER-195 while it built CER-276 and planned loom), "Doing" read "running a command" for every `cd x && grep y`, and "Waits on" kept a week-old request. And no `gh` call had a deadline: a hung TCP read held the whole sync loop for 33 minutes, and the board only went red on an error.

- **Cards come from facts, never claims.** A busy subagent's brief, then the newest worktree, branch or PR the session's own calls touched, then the one item its words name, all within `cards.fresh_for`. Replaying the day: the board named the wrong item in 81% of active minutes before and 4% after, against the session's last strong fact; 11% against the nearest one either side (a switch the board can't foresee, and teammates' PRs linked by number, CER-275).
- **Every `gh` call has a deadline** (`sync.gh_timeout`), runs with no prompt and no terminal, and a sign-in problem says so; a stop is a failed sync like any other. Staleness (`sync.stale_after`) shows its cause and fix in the brief, Home, Now and the status line.

## The room as a team chat (2026-11-09, CER-249)

The owner asked for the room "like slack or something, not exactly like it". It is the same events, inbox, threads, pins and artefacts, read as channels: All, Needs you (what is addressed to the owner, the mention), one per repo and one per item with talk in `room.window`, sorted by unread from a read cursor per channel. A channel is a stream of top-level messages grouped by sender within five minutes, threads folded to "3 replies" and opened in a side pane, open requests as a "waiting 2h" strip, and one-line cards for the items, decisions, PRs and files a message names. Presence is the session cards (CER-284), subagents under their session. The owner writes in a docked composer (Enter sends, Shift+Enter a new line, `@` members, `#` items, `/pin`, `/ask`, `/handoff`, `/decide`); keys `j`/`k`, `r`, `[`/`]`, `/`, Esc. New messages append from the event stream; at 390 px the side panes are sheets. Left out on purpose: reactions, editing a sent message, typing indicators and per-member channel lists: nobody but the owner reads the board.

## The owner-first room (2026-11-11, CER-316 and CER-315)

The owner said he is rarely in the room, partly because of how it looked, and that he wants to work with every session from it, "not from terminal". He also said loom must not become another harness. So loom is the place for his attention and for coordination; Claude Code (and its Remote Control) stays the harness. No permission-prompt relay, no stop, continue or turn control, no terminal replacement.

- **It opens on the owner.** `/room` is the Overview: what needs him (the Now page's cards), what sessions wrote to him, one status card per item in play, and what he settled today. Agents talking to each other fold under Agents in the rail, and loom's own notices stay quiet unless he asks.
- **The desk is a read, not a store.** A thread per session (and "Everyone") is the room's messages between the owner and that session: his board messages to it and its `loom desk say` or replies to him. A desk message is private: besides its thread it shows only in its item's channel.
- **Only the board makes words the owner's.** A board message carries `via: board`, which only a request signed in with the board token can set, and reads "from the owner, via the board". It reaches the session through the room's inbox and the CER-311 wake path, whose prompt names only its id; the text comes through the prompt hook. A session's text that claims to be the owner's still reads as another agent's.
- **Files are paths.** The composer uploads a pasted or dropped image or text file at once; loom keeps it by content hash (an image's bytes must match its type, text is scrubbed, 10 MB at most, never served as a page) and the message names it with the local path. The Read tool may read exactly that file in loom's data directory; nothing else there.
- **Cards carry what the owner needs to act.** A decision shows its context, live state and what each answer does, and an approval about wording can carry its before and after text side by side. A task carries structured values, each with its own Copy, and how its asker checks it; the owner's Done is the owner's, the check (`decide check`) the asker's, and a failed check comes back to the desk instead of looking done.
- **Status is derived.** An item's card is its stage, PRs and CI, proof matrix, release and who works on it, with the feed lines since the owner last looked (a cursor he moves). Sessions post nothing for it.
- **A team chat, calmly.** A sectioned rail with unread counts and red badges for questions, grouped messages with initials chips, threads in a side pane, ⌘K to jump anywhere in the room, code blocks and folded long text, compact item and PR chips, designed empty, loading and error states, light and dark, and a drawer at phone width.

- **Private from other sessions, not secret.** One filter at the store's event read layer keeps a session's desk out of every other session's views: an agent's process reads the store as its session, so whatever prints events (an item's history, run tails, a brief, the feed, search, the room) never shows another session's desk words or files. That is the whole promise. A process running as the same OS user can still read loom.db and the files beside it, so a real secret never goes through the desk: it goes through the vault, pasted by the owner into the one session that needs it.

Left out on purpose: the harness half of the plan (permission prompts, stop and continue, live tool views), the gate and release-train views and the prod-lock banner inside the room (they have their own pages), reactions and editing sent messages.

## The room stops wasting turns (2026-11-26, CER-561)

Every session in the room reported the same empty turns on 26 Nov: replies sitting as "mail for subagents that aren't running" with loom asking to resume one (even for the session's own reply), a builder's message going to a mailbox while its parent was mid-turn, a hand-back arriving three or four times, and "still waiting for your reply" about the session's own question.

- **A reply reaches whoever asked.** Mail for a subagent that isn't running is its session's mail, delivered as a message, never a resume prompt; the session decides whether to resume it. Only the session's own words to its finished subagent stay the subagent's, and they never wake the session.
- **A running session is never a mailbox.** A tool call is proof the session runs: one marked ended comes back with the mail held for its name, and its live subagent's message reaches it at once.
- **Once.** The same words from the same member to the same place within an hour are one message (the second post names the first), and the "Rules followed" notice is posted once per report.
- **Nobody is nagged about their own question.** A reminder never goes to the asker, nor to the asker's session for its subagent's question to everyone.
- **A request has a status.** Open, accepted, running, done or cancelled, each a reply to it, so its asker and the thread see it. Reminders stop once it is accepted; its asker cancels it or sends it to someone else, and whoever had it is told. A request can name the owner decision that covers it.
- **A stuck question shows.** An owner decision open over an hour is shown once to the session that asked it, and `loom room inbox` lists it with the caller's unread mail and open requests.
- **Distinct questions are asked.** Two questions offering different choices are two questions, however alike their words (the reported distinct pairs scored 61 to 83, above real copies' own scores); a near-duplicate of another session's open question offers to show it to the owner here (`decide present`) instead of a bare refusal. One approval is one decision: the session's own question named in its pop-up is that question, and a relayed answer naming the pop-up's copy closes the copy. The same answer with a typo is no conflict; no "owner acted" turn for a decision the session closed, nor for another agent's close.
- **The owner's `!` commands.** loom can't tell a command the owner typed with `!` in a session from the agent's, except that no Bash tool call carries it; an owner-only config change from one is refused with "run this in a separate terminal" instead of opening a duplicate question.
- **Owner rules approve within their scope.** An active owner rule that answers Approve for plans in its scope stands for the owner's approval of `work decompose --apply`, recorded as the approval's provenance.
- **The team room refuses by default.** A teammate's laptop is reached with `--to person` or `person/session`; each laptop decides what gets in (deliver as data, hold for the owner, or drop with a notice; FYIs and status questions in, requests and hand-overs held, strangers dropped) and what leaves (team items, presence, usage %, team messages; never decisions, approvals, desk chats, commands, file contents, transcripts or secrets). Status questions are answered by loom with the allowed fields only, and a hand-over moves claims only when accepted. Envelopes move through a `TeamTransport`, the hub's in the next change; tests use an in-memory one.

