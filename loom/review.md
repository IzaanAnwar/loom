## Findings
- Each blocker or should gives file:line and proof: a failing test, a command and its output, or a line-by-line trace. No proof, no finding.
- At most 3 nits.
- A bug the change did not introduce is pre-existing: it never blocks, it becomes an item.
- The summary starts with the count by severity (`0 blocker, 1 should, 2 nit`), or says "nothing to fix".

## Depth
- low: no AI review rounds; CI and the council are enough.
- medium: one review round; a re-review reads the diff since, plus its direct callers and callees.
- high: the full loop, a fresh final review and a security review.

## Lenses
- Security: no secret or personal data in logs or output; no injection from anything a user, a file or an API sends.
- Performance: no N+1 or unbounded query; every new query has an index.
- high: data and schema: constraints, migration safety, old and new code running side by side, no data loss.
- high: concurrency: locks, retries, redelivery and idempotency.

## Layers
- A check that did not run is missing, never green: a suite that skipped is "skipped", not "passed".
- Prefer a fix a cheap layer keeps (types, a test, lint, CI) over a new review rule.
