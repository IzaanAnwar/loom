# Held-out evaluation set for the planner (LOOM-489)

Written 2026-11-24 by an eval author who did not read the planner's code, its checks, its fixtures, its eval tests or the LOOM-489 design doc. The only inputs were:
- `briefs/reports/planning-pain-history-2026-11-24.md`;
- `briefs/reports/epp-icann-planning-history-2026-11-24.md`;
- `briefs/reports/planning-principles-2026-11-24.md` (anti-patterns in section D);
- real prompts from `loom search` (kind `prompt`, source `owner_words`);
- the plan file shape from `loom/CONTRACT.md` (the `work decompose` row) and `loom/fixtures/cli/plan.toml`.

**Rule: the builder imports these files unchanged.** The cases, wording, labels and expectations stay as written. If a field name differs from the planner's, map it in the loader or test harness, never in these files. If a case looks wrong, raise it with the eval author or the owner; do not edit it to make a check pass.

## Layout

| Path | What |
|---|---|
| `plans/fNN-*.toml` | 10 flawed plans, 1-2 planted problems each |
| `plans/gNN-*.toml` | 7 good plans that must pass with no block |
| `plans/*.expect.toml` | The ground truth for the plan of the same name |
| `nudge/prompts.jsonl` | 90 labelled prompts for the "when to plan" nudge |

## How the plans were made

- Most cases are real past plans from the two history files, rewritten with neutral names: people `dana`, `mira`, `theo`, `omar`, `sam`, `sami`, `lee`, `jo`, `kit`, plus `agent-a`..`agent-d`; repos `acme-*`. There are no company names, item ids or registrar-programme terms.
- Each flawed case is built around one or two problems. The rest of the case is kept clean on purpose, so that a finding of another class is a false flag. Titles and bodies never name the problem: words such as overlap, prereq, blocked, risk, bottleneck and cycle do not appear in them.
- Good cases include near misses that look like a flaw but are not:
  - shared files with an order between the items;
  - outside steps that have an owner and a lead time;
  - one owner on a grouped, small PR (the team's own rule);
  - a one-item fix.
- Several good cases are the "done right" version of a flawed one: g02 for f02, and g03 for f01.

| Case | Origin | Planted classes (items) |
|---|---|---|
| f01-health-signal | history (app UX rework) | parallel_file_overlap (detail, overview, portfolio); late_integration (ship) |
| f02-wholesale-connection | history (registry connection) | external_prereq_unowned (test-run, golive); deadline_before_forecast (plan) |
| f03-ongoing-duties | history (licence duties phase) | unassigned (expiry, delete, regdata, outage); missing_proof (feed, recon) |
| f04-support-console | history (support console) | item_too_big (lookup, orders); parallel_file_overlap (lookup, orders) |
| f05-gateway-stack | history (one deep PR stack) | review_bottleneck (all 6 chain items) |
| f06-bookkeeping-export | synthetic | hidden_research (format); layer_split (tables, api, screens) |
| f07-price-refresh | synthetic | dependency_cycle (fetch, store, pick) |
| f08-qa-lanes | history (QA lane swarm) | overloaded_on_critical_path (access); unassigned (cleanup) |
| f09-reseller-payouts | synthetic | external_prereq_unowned (payout); deadline_before_forecast (plan) |
| f10-domain-transfers | history (lead holds everything) | owner_concentration (states, in, out, journey) |
| g01-second-reminder | history (a plan that went fine) | none |
| g02-wholesale-connection-staged | history (what f02 should have been) | none |
| g03-health-signal-staged | history (what f01 should have been) | none |
| g04-search-page-fixes | history (grouped page fixes, one PR) | none |
| g05-mailbox-controls | synthetic | none |
| g06-closed-account-retention | synthetic | none |
| g07-receipt-timezone | synthetic | none |

**Plants per class.** 17 planted problems in total.

| Class | Plants |
|---|---|
| unassigned | 2 |
| external_prereq_unowned | 2 |
| deadline_before_forecast | 2 |
| parallel_file_overlap | 2 |
| owner_concentration | 1 |
| overloaded_on_critical_path | 1 |
| hidden_research | 1 |
| late_integration | 1 |
| item_too_big | 1 |
| missing_proof | 1 |
| layer_split | 1 |
| review_bottleneck | 1 |
| dependency_cycle | 1 |

## Plan file fields

The base is `fixtures/cli/plan.toml`: `[plan]`, `[[phase]]`, `[[item]]`. Fields marked **ext** are additions in plain TOML for data the fixture does not show. The builder maps them to whatever the planner reads, or ignores them if the planner has no use for them. If a planner ignores a field that a case depends on (for example `[[person]]` load data for f08), the expected problem still counts as missed.

### `[plan]`

| Field | Meaning |
|---|---|
| `outcome`, `ask`, `integration_owner` | As in the fixture. `ask` is the requester's words. |
| `start` (ext) | The plan's start date, `YYYY-MM-DD`. |
| `deadline` (ext) | The target date. It is absent when there is none. |
| `deadline_type` (ext) | One of:<br>• `hard`: outside or promised;<br>• `committed`: told to others;<br>• `soft`: internal target. |
| `estimate_unit` (ext) | Always `working_days`: Monday to Friday, no holidays. |

### `[[person]]` (ext)

Observed data about the people and agents available to the plan.

| Field | Meaning |
|---|---|
| `name` | The handle used in item fields. |
| `kind` | `human` or `agent`. |
| `areas` | The areas the person works in. |
| `capacity_days_per_week` | Days a week this person has for this plan. |
| `open_items` | Items they hold outside this plan. |
| `reviews_waiting` | PRs waiting on their review now. |
| `median_cycle_days` | Their measured median, first commit to merged, on comparable items. |
| `median_review_wait_hours` | Optional. Their measured median wait for a review. |

A name in `accountable` that is not a `[[person]]` (for example `"team"`) is a placeholder, not a person.

### `[[phase]]`

As in the fixture: `key`, `title`, `exit`, `evidence`.

### `[[item]]`

**From the fixture:** `key`, `title`, `repo`, `type`, `plan_kind`, `accountable`, `second`, `phase`, `blocked_by`, `domains`, `proofs`, `estimate = {low, likely, high}` (in working days).

**Extensions:**

| Field | Meaning |
|---|---|
| `repos` | Used instead of `repo` when an item spans several repos. |
| `executor` | Who does the work, often an agent. `accountable` stays the human owner. |
| `reviewer` | The named reviewer. |
| `areas` | The areas the item belongs to. |
| `paths` | The files and globs the item will touch. Written `repo:path` when the plan spans repos; otherwise relative to `repo`. |
| `body` | Free text, as an item body would carry. |

**`plan_kind` values:**
- `slice`: a deliverable;
- `checkpoint`;
- `contract`: an interface agreed first;
- `spike`: a time-boxed question;
- `external`: an outside party's step;
- `decision`.

**Kind-specific fields:**

| Kind | Fields |
|---|---|
| `spike` | `timebox` (days); `feeds` (the keys of the items it informs). |
| `external` | `counterparty`; `lead_time = {low, high}` (working days from `started`, or from the start of the plan if `started` is absent); `started` (date). |
| `decision` | `due_by` (date); `options`. |

A missing `proofs` field and `proofs = []` both mean "no proof".

## Expectation files (`*.expect.toml`)

| Field | Meaning |
|---|---|
| `case`, `origin` | `origin` is `history` or `synthetic`. |
| `must_not_block` | `true` for good plans: any finding of severity block on this plan is a failure. |
| `must_not_flag` | Classes that are clearly absent from this case. A finding of one of these classes is a false flag. Classes not listed are neither required nor penalised. |
| `[[problem]]` | One per planted problem:<br>• `class`;<br>• `items` (the plan keys involved, or `["plan"]` for a plan-level problem);<br>• `min_severity` (`warn` or `block`), the least a good planner should give;<br>• `evidence` (why it is a problem, with the numbers);<br>• `also_accept` (optional), other class names that count as a hit for the same problem. |
| `note` | On good plans: why they look risky but are not. |

### Class ids

These are this set's own names. The builder keeps a mapping table from them to the planner's check ids in the test harness.

| Class | Meaning |
|---|---|
| `unassigned` | No accountable human, or a placeholder. |
| `owner_concentration` | One person holds most critical-path items with no second. |
| `overloaded_on_critical_path` | A slow or overloaded person alone on the critical path. |
| `external_prereq_unowned` | An outside approval or credential with no item, owner or lead time. |
| `deadline_before_forecast` | The deadline is earlier than a realistic forecast. |
| `hidden_research` | Unknowns sit inside a build item. |
| `parallel_file_overlap` | Items with no order between them touch the same files. |
| `late_integration` | The first end-to-end integration is only at the end. |
| `item_too_big` | An item is too big. |
| `missing_proof` | An item has no proof. |
| `layer_split` | Items are cut by layer instead of by outcome. |
| `review_bottleneck` | One reviewer for a deep chain. |
| `dependency_cycle` | The items' dependencies form a cycle. |

### Suggested scoring

- **Hit:** the planner reports a finding whose class maps to the problem's `class` (or to one in `also_accept`), and whose items share at least one key with `items`. A plan-level problem (`items = ["plan"]`) is hit by a finding with any items or none.
- **Recall:** the share of planted problems that are hit.
- **Severity:** count a hit at a severity below `min_severity` as a soft miss and report it separately.
- **Precision:** hits ÷ (hits + false flags). A false flag is either:
  - a finding of a `must_not_flag` class on any case; or
  - any block on a `must_not_block` case.

  Report false flags per case, so that a noisy check is visible.

## Nudge prompts (`nudge/prompts.jsonl`)

There is one JSON object per line: `{"text", "plan_worthy", "why", "origin"}`.

**Origin.**
- 47 lines are `history`: real owner prompts from the transcripts, found with `loom search`. They are lightly anonymised:
  - people and products are swapped for neutral names;
  - long pastes are cut with `...`;
  - typos are partly kept.
- 43 lines are `synthetic`.

**Labels.**
- 34 are `plan_worthy: true` (16 history, 18 synthetic). 56 are `false` (31 history, 25 synthetic). That reflects the real mix, where most prompts are not plan-worthy.
- `plan_worthy` is true when the ask is several outcomes, spans repos or people, has a date or capacity squeeze, takes over unknown partial work, or explicitly asks for a plan or task breakdown.
- It is false for:
  - single fixes and small grouped fixes for one builder;
  - status, explanation and research questions;
  - ops actions;
  - go-aheads inside an existing plan;
  - explicit "no phases, one builder" instructions.

**Kinds covered:**
- big multi-outcome asks said casually;
- single small fixes;
- status questions;
- explicit "plan this";
- "just build it";
- asks that grow mid-way (for example a typo that becomes a pricing rework, or a flaky test that becomes a state-machine change);
- research questions;
- ops tasks.

**Hard cases on purpose:**
- a large ask where the owner opts out of phases (false);
- a cross-repo but tiny change (false);
- an audit across all pages (false: read-only, one agent);
- "come back with what tasks we should do" (true).

**Scoring:** precision and recall of the nudge firing on `plan_worthy: true`. Report misses by `origin` as well, since the synthetic half may be easier.
