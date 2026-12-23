# Outcome: <working behavior or engineering capability, stated as a result>

**Owner:** @person (one accountable owner; on a parent item, this is the integration owner)
**Repo:** <owner>/<repo> (where the work happens; a parent spanning repos lists each)
**Owns / touches:** <modules, services, contracts this item mainly changes; a coordination boundary, not a lock>

## Why
<the problem it solves and for whom, in a reader's words; what happens if it isn't done>

## Scope
### In scope
- <what this delivers>
### Out of scope
- <what it deliberately leaves out, so nobody assumes it>

## Proof
- [ ] <specific test or reproducible demonstration, environment and expected result; Given <state>, when <action>, then <result> where it fits>

## Context and constraints
<only facts that materially constrain the work; link architecture/invariants. Dependencies are `--blocked-by` links, not prose.>

## Who does what
- <person>: <their part> (people only; agent sessions are tools, not owners)

## Risks and dependencies
- <what could make it late or wrong, and what it waits on outside this item>

## Checkpoints (parent, or a substantial single-owner item; delete otherwise)
1. <demonstrable integrated result and its evidence: QA journey, contract or integration test, demo command> (needs ITEM-…, ITEM-…)

## Discoveries and changes
<update only for meaningful scope discoveries, decisions and blockers>

## Owner needed
<anything waiting on the owner, with the exact command or link, what it unblocks and since when; or None>

## Evidence / handoff
<PRs, CI checks, environment/revision, QA evidence, residual risks and next step>
