---
name: plan-work
description: Break down and allocate a substantial feature, ambiguous or cross-repository change, or anything two or more engineers will build in parallel. Inspects code and active work, asks only plan-changing questions, cuts work by real dependencies into a few independently verifiable items with one owner each plus an integration owner, critiques the breakdown, proposes the plan in loom (`work decompose --propose`) for the owner to approve, then the items are created from it. Not for small fixes.
---

# Plan so engineers build in parallel and integrate early

**Scale first.** Match the structure to the work:
- **Small** (one engineer, a day or two, nobody else's area): don't plan. Create at most one item with `loom-work`, then use `execute-work`.
- **Substantial, but one owner and one outcome:** do steps 1–3 briefly, then create one item that holds the outcome, the proofs and any checkpoints. No children.
- **Several owners, or genuinely separable outcomes:** the full process below, with a parent item and children.

## 1. Understand before asking
- **Code.** Read the affected repos' instructions, the relevant code and architecture docs, and the contracts involved (APIs, schemas, events, shared packages).
- **Active work.** Check the open items (`loom work list`, `loom work find`), what is already planned (`loom work list --horizon next`, `--horizon later`, the board's Planned page), live runs and their domains (`loom run list --live`, `loom capacity`), open PRs in affected repos, and recent merges. Note who owns what now and where this feature would collide with it.
- **Current state.** Separate what exists, what is deployed and what is verified. Don't plan work that's already done.

## 2. Ask only what changes the plan
Ask one batch of questions, usually five or fewer, each with your proposed default. Ask about:
- **Outcome and acceptance:** what must demonstrably work, where, and for whom.
- **Decisions only a human can make:** product behaviour, architecture with lasting cost, and anything touching security, compliance or money.
- **Staffing:** who is available, whether they work across repos or specialise, and who will own integrating the whole capability.
- **Hard constraints:** deadlines, and what must not change.

Ask through the structured question tool, record each with `loom decide ask`, and list unanswered questions in the "Needs you" block (see Owner attention in `AGENTS.md`). If a business rule keeps producing edge cases, propose a simpler rule to the owner. Don't ask what code or items already answer. If an answer wouldn't change the breakdown, assume it and say so.

## 3. Find the structure
- **Shared foundations** that several items need (schema, contract, shared library, infra). Keep them small and do them first.
- **Unstable interfaces** between items. Settle each one first as a contract or stub (types, OpenAPI, fixture, fake), so both sides can build against it in parallel. An unsettled interface between two owners is the main source of blocking and overlap.
- **The critical path:** the longest chain of real dependencies. Shorten it by stubbing, splitting or reordering.
- **Risky unknowns** (an unfamiliar system, a third-party behaviour). Put a short investigation item with a clear yes/no result first.

## 4. Cut work items
A work item is **one owner's independently verifiable outcome**.
- **Cut along ownership boundaries** (the modules, services or contracts an item mainly changes), not along frontend/backend lines or into equal sizes. "Owns / touches" is a coordination boundary, not a file lock: it tells others whom to check with. Avoid planning two parallel items that make overlapping changes to the same module or contract. If they would, merge them, sequence them, or extract the shared part as a foundation item.
- **Every item has proof someone else can check:** an integration test, a route or job working against the stub, a passing contract test, or a demo command. Foundations and internal capabilities are valid outcomes; they needn't be customer-shippable.
- **Keep each item small enough to integrate** (merged and exercised) within a few days. If an item can't show proof until everything else is done, it's too big or cut wrong. Keep items small and independently verifiable, but group items in the same repo for one builder and one PR.
- **Usually 2–6 items plus one parent.** More than that means you're planning details the executing agent should discover. Don't list tests, migrations or validation inside items.

## 5. Plan integration, not just implementation
- **A thin end-to-end path first.** The first checkpoint wires a thin path through all the pieces (stubs allowed) and exercises it. Later items replace the stubs.
- **Fit each checkpoint's evidence to the work.** Use a user journey exercised in QA where the repos have a QA environment. Use a contract test, a realistic integration test across the real pieces, or a reproducible demo command for foundations, or where QA doesn't exist. Don't invent a deployment just to have a checkpoint.
- **Name checkpoints by what becomes demonstrable**, for example: "Integration test: one order placed in the UI produces one confirmation request". A checkpoint is its own item (`plan_kind = "checkpoint"`) with an owner and a proof; a phase exit alone has neither. List the items each checkpoint needs.
- **One integration owner** is the accountable owner of the parent item. They are accountable for the capability working end to end: they watch checkpoints, resolve cross-item problems, and own final verification.
- **One item in progress per engineer.** Integrate it before starting the next.

## 5a. Outside the code, people and time (pre-mortem)
Ask: "it is the deadline and this failed: why?" Turn each answer into plan items before you cut code work.
- **Prerequisites are items.** A login, an account, an approval, an outside party's agreement or listing, test data, rights in a cloud console, a daily job's window: each is a `plan_kind = "prereq"` item with an owner and a `lead_time` (elapsed, it uses nobody's capacity), started on day one when nothing blocks it. Bad: "Lane 7 runs the support cases" (and it waits a week for a login). Good: "prereq: support login on qa (owner, 1-2 days)", then the lane.
- **Unknowns are research items**: `plan_kind = "research"` (or `"competitor"`, with `sources`), a yes/no `question`, an `estimate` as the timebox. Bad: "figure out the vendor's limits" inside a build item. Good: "research: does the vendor allow 50 calls a minute? (1 day)" before it.
- **Risks** are `plan_kind = "risk"` items with an owner, a trigger and the mitigation item.
- **Estimates are ranges** (`estimate = { low, likely, high }` working days), never one number; agents' items are sized to one session.
- **Roles are load too:** every item names its `reviewer`; a critical-path item has a `second` who isn't its owner.

## 6. Critique before presenting
Run the mechanical critique and fix every BLOCK before the owner sees the plan:
`loom work decompose <parent> --plan plan.toml --check` proposes owners for items you left unassigned (from who shipped in that repo and area recently, and who carries less now, with the reasons), forecasts P50/P85 per item, phase and plan (each person does one thing at a time, agents share the builder slots, outside waits run in parallel), names the critical path, and lists findings: no or placeholder owner, no proof, cycles, a step only someone outside the team can take that is only described in an item's text (make it a prereq item with an owner and a lead time), open questions inside a build item (a time-boxed look first), two parallel items on the same files, a teammate's open work on them, the parts first proven together only at the end, items cut by layer (data, endpoints, screens) instead of thin slices, one reviewer with a queue on a chain of items, one person holding most of the path that sets the finish date with no backup, a person with weeks of queued work alone on it, a promised date the forecast misses, the parent's existing children left out. The forecast uses each person's days a week and their measured pace pooled with the team's, and moves draws together per person and per kind of item. Exit 3 means a BLOCK remains. Re-cut (spread owners, add prereq items, put the shared part first, add a thin checkpoint, cut scope) and run it again. Only the owner can accept a finding, by its id with a reason in `[plan] accepted`; never a structural one.
Bad cut: by screen or layer ("frontend", "backend", "page A", "page B"), all owned by one person, integrated at the end. Good cut: a thin end-to-end slice first, then vertical slices along module ownership, each with its own proof, shared modules owned once.
Then also check what the tool can't:
- Do two parallel items make overlapping changes to the same module or contract?
- Is anyone waiting on most of the plan? Could a stub or a reorder unblock them?
- Is the dependency chain longer than it needs to be?
- Does any item lack objective proof, or need the whole feature before it can show proof?
- Is any item too big to integrate in a few days? Are there tiny items that should merge?
- Is integration deferred to the end?
- Does each item have exactly one owner, and the whole capability one integration owner? Is anyone overloaded on the critical path while others are idle?
- Are you planning details the executing agent should discover? Delete them.

## 7. Present for approval
Keep it short:
```
Outcome & acceptance: …
Current state: exists / deployed / verified
Assumptions, and decisions needed from you: …
| # | Outcome → proof | Owner | Repo | Owns / touches (domains) | Blocked by |
Start now in parallel: … · Then: …
Checkpoints: 1. <demonstrable result> (needs items 1, 2) · 2. …
Integration owner: @…   Risks: …
```
The items are the plan; don't write a separate plan document. Stop planning once the team can start safely.

## 8. Publish after approval
Use `loom-work`; search first (`loom work find`), so a retry reuses what exists. A one-owner plan is a single item: `loom work new` with its proofs, and you're done.
1. **One parent item** for the capability, the owner's ask: `loom work new "<outcome>" --repo <integration repo> --type feature --accountable <integration owner> --body-file parent.md` (on next, or `--horizon now` when the owner asked for it now), the body from `../../templates/checkpoint.md` (relative to this skill's base directory) with the checkpoints listed.
2. **The plan file**: `[plan]` (`outcome`, `ask`: the owner's words verbatim, `integration_owner`, `deadline` + `deadline_type`, `appetite_days`, `inherited`: each practice the plan keeps as it has always been done, why it is right here, and what the design would be from scratch; while `principles.first_principles` is on, a missing or thin one blocks), `[[phase]]` (`key`, `title`, `exit`, `evidence`), and one `[[item]]` per child as in loom's `fixtures/cli/plan.toml`: `key`, `title`, `repo`, `type`, `accountable` (a configured person, or leave it out for `--check` to propose one), `executor` (`agent` or a person), `reviewer`, `second`, `phase`, `plan_kind`, `estimate`, `lead_time`, `areas`, `domains` (the Owns / touches boundary), `paths` (the files it changes), `proofs`, `body`, and `blocked_by` (plan keys or existing `ITEM-n`) only for real dependencies. An existing child the plan covers names it in `existing`; one already covering an item is edited and linked (`loom work edit --parent`), not planned again.
3. **Propose it:** `loom work decompose ITEM-parent --plan plan.toml --propose` refuses while a BLOCK remains, then opens the approval decision on the parent with the table, the forecast, the critical path, the proposed owners with their reasons and the remaining warnings as its ask, and stores the plan (with the assignments written in), its hash and the forecast as the baseline; a second `--propose` replaces the first. Ask it with AskUserQuestion too. The owner sees it on the Roadmap as ghost rows and can "Approve and create" there, which answers and creates the children in one step. After approval, `loom plan show ITEM-parent` (and the item's Plan panel on the board) shows the plan live: phases and checkpoints, each item's stage, the forecast of what is left against the baseline, and the findings that hold today. A dry run without `--propose` only prints the table.
4. **Apply an approval the owner gave elsewhere:** `loom work decompose ITEM-parent --apply --approved-by D-n` creates every child, dependency and domain in one transaction from the stored plan. It refuses (exit 3) an approval that isn't answered, an answer other than Approve, a `--plan` that differs from the proposed one, and a second apply. An approval decision without a stored plan (asked by hand before ITEM-123) still needs `--plan`.
5. **Children start at `todo`, on the parent's horizon.** A parent the owner put on now gives children `loom next` hands out; the parent itself isn't offered until its children are done or cancelled, then closes on its own evidence. A parent on next or later keeps its children on the Roadmap and Planned page until the owner promotes it. Blocked-by links show what has to wait.
6. **Report the ids**, each with its title in plain words next to it (never a bare list of ids), and the board (`loom ui`). Creating more than a handful of items, or changing someone's existing commitments, needs the approval from step 3.

## Future work and handoffs
- **Wanted, not now:** create it on next or later (`loom work new ... --horizon later`, the default is next), or plan an existing item there (`loom work plan ITEM-n --horizon later`). Only the owner puts items on now; ask when something planned should move up.
- **Untriaged GitHub issues** show on the Planned page; the owner plans them into items there.
- **Each child item's handoff note** (`loom work handoff ITEM-n --set -`) is where its owner keeps the state of the work; the integration owner reads the children's handoffs, not their transcripts.
- **Parallel owners in one repo** claim their areas with `loom session claim repo:NAME <glob>` so a push into another's area warns. Peer sessions ask questions in the room or hand off a whole item with `loom room handoff --work <PREFIX>-n`. The receiving session owns its plan and starts its own subagents within `loom capacity`. Keep work your own subagents can do in your session.

## When the plan changes
Plans change during execution. When a discovery changes items, owners, dependencies or checkpoints, edit the existing items (`loom work edit`: body, parent, blocked-by, accountable, domains) and comment why on the epic (`loom comment`). A child that turns out to be needed is `loom work new ... --parent ITEM-epic` (it lands on next, shown as proposed until the owner promotes it); one that isn't is `loom work cancel --reason`. Every such change by an agent shows on the Roadmap as "plan changes since you looked", so the owner sees it without asking; progress there is counted from states, proofs, PRs and releases, never typed.
