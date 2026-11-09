# Engineering lessons (2026-10-30 to 11-02 build)

Rules from a large pricing and UX build. Short on purpose.

## Reviews
- Big grouped PRs are fine. Each gets one reviewer per concern: money/CAP-CIA, security/contract, UX/accessibility, frontend code, mobile. Add a fresh full-diff review.
- Each reviewer approves its fix plan. A re-review follows the fixes.
- Reviewers mutation-check key guards: break the guard, see a test fail.

## Payments
- A pricing rule that keeps producing edge-case bugs over several review rounds is the wrong rule. Escalate a simpler one to the owner.
- Example: a per-switch-on minimum month was replaced by "a whole unit per billing period".

## Writes to shared environments
- Agents do reads themselves: read-only DB Jobs, `stripe get`.
- Every QA/prod write is an owner-run script: guarded, in one transaction, with an expected-count check and a ROLLBACK on any difference. The agent verifies after each step.
- Watch for stdout noise that breaks JSON parsing.

## Secrets
- Pass them only in an environment variable for a single command.
- Never write them to files, logs, PRs or commits.

## Local testing
- One heavy test run at a time: `loom lock run heavy -- <command>`. The lease is freed when the command exits, also on OOM, and a lock whose process is gone is reclaimed. The PreToolUse hook denies an unwrapped heavy run.
- Testcontainers silently skips the Postgres tests unless `DOCKER_HOST=unix://$HOME/.orbstack/run/docker.sock` is set, so a "green" run can test nothing. Check that the DB tests actually ran.
- jest with `--maxWorkers=3`.
- No stress or load generators on the laptop; use CI.

## Tests
- No wall-clock or date-dependent assertions. Inject the clock, pin report days, wait on events, not deadlines.
- The org-aks CI runners are slower and expose these.

## Agent continuity
- Usage limits, account switches, outages and session restarts stop subagents. Resume each one with a message that says "check `git status` first".
- Keep worktrees persistent under `.worktrees`. Remove merged ones to save disk.

## Time-based tests
- For tests tied to a clock, such as QA's daily billing anchor, schedule checkpoints with one-shot timers instead of polling. Record each checkpoint in a log file.

## Watching runs
- Watch every run you trigger.
- Read per-test E2E results. Never trust the workflow conclusion alone.
