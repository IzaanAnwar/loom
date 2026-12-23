---
name: review-work
description: Review a change (a PR, a branch or local commits) before it merges, using loom's review loop. It runs up to 3 independent review rounds; if real bugs remain after round 3, it plans the fixes with the user and reviews again. A fresh final review follows. The review holds the change to the repo's AGENTS.md, CLAUDE.md and project skills, with extra care for database design and system architecture. Before building, it asks whether to ship one PR per task or group related work into one bigger PR. Use for every review before merging to a release or main branch, when the user says "review", "sol loop" or "review loop", or when a builder finishes a change.
---

# Review work until it's robust enough to merge

The goal is simple: only robust, well-designed code reaches the release branch. Hold every change to that bar, whatever its size.

## 0. Before building: one PR or one grouped PR?

When work is about to start, or several related items are queued, ask the user once with the structured question tool. Recommend an option, explain it, and give a concrete grouping.

- **One PR per task.** Each PR is small and fast to review, so a failure stays isolated and easy to revert. The cost is more CI runs and more merge and deploy steps.
- **One grouped PR**, with one commit per item, for related work in the same repo and release: for example "all the payment API fixes" or "the pricing copy across pages". It means fewer CI runs and one coherent review of the whole change. Its only real downside is load: the review rounds are bigger, which costs the agents more time and tokens and puts the user's laptop under heavier local test runs.

Suggest how to group, by repo, by release and by shared files or contracts. Never group across a deploy-order boundary, such as an expand step that must reach prod before its contract step. Tell the user that either way you'll work hard to make sure only robust code goes into the release. A grouped PR gets proportionally deeper review and tests, not less.

Then push late. Iterate locally: build, run local tests, and review the local commits from a separate review worktree, never the builder's. Push once the change is believed robust. Every push costs a full CI run.

## 1. Read the rules of the repo first

Read the repo's `REVIEW.md` first if it has one: what failure looks like there, the paths that always get the full loop, the paths to skip. Then its `AGENTS.md`, `CLAUDE.md`, `DECISIONS.md` (or similar), and its project skills (`.claude/skills`, the plugin skills it lists). Every brief and every review holds the change to them. If the repo has none, use its existing patterns as the standard.

For a PR, run `loom review brief <pr>` (URL or `repo#N`) and put its output in every reviewer's brief. It gives the PR's risk tier from its changed files (low, medium or high; never the author's word) and only the lines of the repo's review profile that apply: loom's default, the repo's `REVIEW.md` (or the owner's board rules where there is none), and the sections of `AGENTS.md` and `CLAUDE.md` that name the changed paths. The tier sets the depth below: low is a self-check plus CI, medium one round, high the full loop plus a fresh final review and a security review.

## 2. Scope the change

- Find the base: for a PR, `gh pr view <n> --json baseRefName,headRefOid`, then `git merge-base HEAD origin/<base>`. For local work, the merge-base with the default branch.
- Review in a **separate, detached worktree** at the head, so the builder's checkout is never disturbed.
- State the intent and what's out of scope in 1–2 sentences. Run the checks that cover the change, and note any that are missing or already failing.

## 3. Up to 3 review rounds

The orchestrator arranges an independent reviewer for each round. Give the reviewer only the brief. Use the external reviewer or your own reviewer subagent as described below. Ask peer sessions for context when needed.

- **Reviewer:** `loom review external --brief BRIEF --repo REVIEW_WORKTREE --out OUT`, in the background, runs the second-model reviewer the config names (`[review.external]`: a command and a model; this skill's `scripts/codex-review.sh` is a Codex CLI adapter). A second model catches what the builder's own model misses. Exit 3 means none is configured, its model is unavailable or it timed out: send the same brief to one fresh Claude subagent, read-only, and note that in the ledger. That is the default when nothing is configured. Exit 1 or no reply is not approval: retry once, then Claude.
- **One reviewer per round.** It must not edit, commit, push, comment on PRs or start subagents or other reviewers. Don't edit the scoped files while it runs; wait for its notice instead of polling.
- **The round 1 brief** (write it to a file):

  ```
  Review only. Do not edit, commit, push, comment on PRs, or start subagents.
  Repo: <abs path> Base: <sha> Intent: <intent> Out of scope: <scope> Checks: <results>
  See: git diff <base> [-- <paths>]; git status --short (read untracked).
  Hold to AGENTS.md, CLAUDE.md, REVIEW.md and <loom review brief output>.
  Read surrounding code. Find bugs, broken callers, mismatch with intent. Skip style unless it hides a bug.
  Hold to the smallest change. Flag code, tests or guards the intent does not need.
  blocker = intended case wrong. should = real bug callers will hit, in intent. nit = the rest.
  Reply: VERDICT: APPROVE or CHANGES, then one line per finding:
  S1 [blocker|should|nit] <file>:<line> <claim>. Repro: <command and output>. Fix: <suggestion>
  Then a "## First principles" section: what in this change is habit, is it right here, and what did it settle for?
  ```
  While `principles.first_principles` is on, the gate counts a head review only when its recorded evidence (`loom evidence add --kind review`) carries that section with a real answer.
  For money, auth, personal data or schema changes add the security lens (the `secure-code-guardian` skill): money, tenancy, secrets and contact data in logs, rollout with old and new pods, migration safety.
- **Round 1 is a full review** of the base diff. Round 2 reviews the changed code and the findings still open, and marks each old finding `resolved` or `still open: <reason>`. From round 3, the reviewer gets only the diff since the last round, the direct callers and callees of what it changed, and the ledger, and never raises a finding that was already answered.
- **Severity:** `blocker` means the intended case is wrong. `should` means a real bug callers will hit, within the intent. `pre_existing` is a bug the PR didn't bring in: it never blocks the PR, and goes to a new item or a mistake class. `nit` covers everything else: other paths, rare cases, small performance gains, extra compatibility, style.
- **A blocker or should needs a repro.** The finding gives the exact command, the output it printed, and the output the intent requires: a failing test, a script or a CLI call. Without a repro it is a `nit`, which the author may decline in one line. Each finding also names its bug class (`MC-n` or a short name), and the fix covers every instance of that class in the diff, not only the line the reviewer pointed at.
- **Rerun before it counts.** The author (or the orchestrator) reruns the repro on the reviewed head. If it still fails, fix it; if it passes, the finding is `unproven` and dropped. A reviewer's words alone never block.
- **Record each finding:** `loom finding add "<what is wrong>" --pr <repo>#<n> --severity blocker|should|nit|pre_existing --repro-file <file> --bug-class <class> [--file <path>]` (a pre-existing one with `--link ITEM-n|MC-n`). Settle it with `loom finding resolve F-n --outcome fixed|declined|unproven|dup|intentional|didnt_matter`; `fixed` and `unproven` take `--tool-use <toolu_…>`, the Bash call of the rerun. A fixed blocker or should becomes a `code_defect` caught before merge; give it `--class MC-n` (or `--new-class`) so repeats turn into enforcement. A finding that is a broken repo rule takes `--bug-class agents_md` (or `claude_md`, `design_md`, `review_md`, `skill`, each optionally `:<section>`, as `agents_md:how-we-work`): once resolved `fixed` or `intentional` it is a `process_skip` in that rule's class for the repo (a rejected one never counts), and the second confirmed one opens the item that makes it impossible (the `correct` skill). The Learning page shows each reviewer model's false-blocker rate and the escaped defects whose review passed.
- **Always add these lenses:**
  - **Database design:** schema shape and normalisation, constraints, indexes for every new query (and the cost of every cron query), migration safety (lock timeouts, expand/contract, rollout with old and new pods side by side), and data loss.
  - **Architecture:** one path per concern (extend the shared mechanism, never a parallel per-provider copy), clear ownership boundaries, contracts between services, idempotency and retries, concurrency (row locks, redelivery, out-of-order messages), and failure modes.
  - **Money, security and privacy,** when they apply: consistency for money (the quote equals the charge, one redemption, holds released on every failure), tenancy, secrets and personal data kept out of logs, and least privilege.
  - **Quality** (the `code-quality-guardian` skill): the smallest correct change, no over-engineering, no comment pollution (comments only for a non-obvious why), clear names and boundaries, and tests that fail without the fix.
- **Answer each finding yourself.** If you agree, make the smallest fix with one focused failing-first test. If you disagree, say why with evidence (file:line, a test, output). A nit or out-of-scope finding is declined in one line and listed as a follow-up. Don't agree just to end the loop, and don't let review grow the diff: cut first.
- **Owner-facing summaries:** Name every item in owner-facing text with what it is in plain words next to its id (`ITEM-123 (the app keeps a guest's cart after sign-in)`, a PR, a ticket, a `D-n`), never a bare id or a bare list of ids (AGENTS.md, Owner attention).
- **Keep a ledger:** the `F-n` ids, severity, outcome, and the reviewer model and usage if the tool reports them (never guess usage).
- **Each round's summary starts with a count by severity** ("0 blocker, 1 should, 3 nit, 1 pre-existing"). When nothing needs fixing, it says so in one line.
- **Stop early** if a round returns only nits.

## 4. Still finding bugs after round 3

Don't keep looping blindly. Plan the fixes:

1. List every open `blocker` or `should` with its evidence.
2. Write a short fix plan: what changes, why, and what you deliberately won't change.
3. Check the plan with the user when it touches product, money, schema or security. Otherwise decide it yourself and record why.
4. Apply the plan, then review the changed code again. Money, security, data loss and concurrency get up to 5 rounds in total.
5. **Budget:** 3 rounds by default; up to 5 only for security, permissions, auth, data loss or concurrency while a blocker or should stays open with evidence, or when the user asks. The end of the budget is not approval: an item still disputed after two replies goes to the user with both sides in 2–3 lines each.
6. If two reviewers keep disagreeing on the same point, make the call yourself on correctness and safety (for example, keep a key rather than risk losing a paid certificate), write the trade-off in the PR, and move on.

## 5. Final fresh review

After the rounds agree, one **fresh** reviewer (a new Claude subagent, read-only) reviews the whole final diff together with the ledger. If it finds a real blocker or should, fix it and run one more round on just that change. A change made after the final review gets its own quick review before merging. Even a small fix commit gets one.

## Record the mistakes a review catches
A finding that came from an agent's wrong assumption, a claim it retracted, a required step it skipped, or instructions that disagree is a mistake record, not only a review comment. The reviewer (or the orchestrator, from the reviewer's report) records it with the tool call that shows it and every field it can link: `loom mistake add --kind <kind> --tool-use <toolu_…> --detected-by reviewer --fix <commit|repo#N|file> --impact <repo#N|run|URL> [--work ITEM-n]`. Facts and links only: no story of why it happened (an agent's note is stored as an unverified claim). See Mistakes in `loom-work`.

## 6. Merge and evidence

- Merge only when CI is green on the current base, and with the repo's merge tool if it has one. Merge, never rebase or force-push.
- Record the review in loom. A reviewer subagent ends its final report with two adjacent lines per PR it reviewed, and loom records each pair as its run's review evidence for that PR when the run ends (the SubagentStop hook), so it needn't run anything itself:

  ```text
  Review verdict: pass        (or fail)
  Reviewed: <owner>/<repo>#<pr>@<full 40-character head sha it read>
  ```

  Write them unquoted and outside code blocks. A pair counts only while that sha is still the PR's head.

  Anyone else records it with `loom evidence add --work ITEM-n --kind review --pass --ref <repo>#<pr> --revision <sha> --file <ledger>`, for the head that was reviewed. Recorded by the builder's own run it doesn't count as independent. Once every check passes on that head the PR is ready to merge, with no approval asked (`loom gate check --pr <PR> --before merge` says what is missing).
- PR bodies say "Review round N", with no tool or model names. Models and usage belong in the ledger.
- A grouped PR carries its layered review as recorded evidence (the template's "Review layers": independent review, security or money lens, fix plan, fresh final review, CI on head, QA per item); "review rounds: N" alone is not enough.
- A reviewed PR isn't done. QA evidence on the deployed build comes next (see `execute-work`).

## Proportional depth

Small CI, workflow, config or copy changes get a self-check plus green CI. Money, security, concurrency and schema changes get the full loop. loom's own dev-tool changes follow the user's rule for loom; often that's a self-check and a merge.

## Reporting to the parent session

Builder subagents post milestones to their orchestrator with `loom room say --to parent` (PR head, CI result, blocker). They ask questions with `loom room ask --to parent --wait --timeout 30m` and return their final report to that session.
