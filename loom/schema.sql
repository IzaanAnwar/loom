-- loom schema v19. Columns marked "projection" are written only by event projection
-- (src/domain/project.rs) and recreated by `loom rebuild`.
-- Timestamps are UTC RFC 3339 with milliseconds ("2026-11-03T10:00:00.000Z"), so text order is time order.
-- JSON columns hold arrays or objects as text.

CREATE TABLE IF NOT EXISTS meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS actor (
  id        TEXT PRIMARY KEY,               -- humans: login-like slug ("ada"); agents: "agent:<type>"
  kind      TEXT NOT NULL CHECK (kind IN ('human', 'agent', 'service')),
  name      TEXT,
  gh_login  TEXT UNIQUE,
  linear_id TEXT UNIQUE,
  is_self   INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS work (
  id             TEXT PRIMARY KEY,          -- ITEM-n
  num            INTEGER NOT NULL UNIQUE,
  title          TEXT NOT NULL,
  body_md        TEXT NOT NULL DEFAULT '',
  type           TEXT NOT NULL CHECK (type IN ('feature', 'bug', 'chore', 'test', 'docs', 'ops')),
  repo           TEXT,
  areas          TEXT NOT NULL DEFAULT '[]',
  priority       TEXT NOT NULL DEFAULT 'none' CHECK (priority IN ('urgent', 'high', 'medium', 'low', 'none')),
  risk           TEXT NOT NULL DEFAULT 'medium' CHECK (risk IN ('low', 'medium', 'high', 'critical')),
  parent_id      TEXT REFERENCES work (id),
  accountable_id TEXT REFERENCES actor (id),
  created_by     TEXT NOT NULL,
  created_at     TEXT NOT NULL,
  ext_source     TEXT CHECK (ext_source IN ('linear', 'github')),
  ext_ref        TEXT,
  -- projection
  state           TEXT NOT NULL DEFAULT 'todo'
                  CHECK (state IN ('backlog', 'todo', 'in_progress', 'in_review', 'done', 'cancelled')),
  state_since     TEXT,
  overridden      INTEGER NOT NULL DEFAULT 0,  -- state set by an owner move the evidence does not support
  block_note      TEXT,                        -- the open `work block --reason`
  blocked         INTEGER NOT NULL DEFAULT 0,
  blocked_reasons TEXT NOT NULL DEFAULT '[]',
  exec_summary    TEXT NOT NULL DEFAULT '{"worst":null,"counts":{}}',
  released_in     TEXT,
  horizon         TEXT NOT NULL DEFAULT 'now' CHECK (horizon IN ('now', 'next', 'later')),  -- v6
  plan_rank       REAL,                        -- v6: the owner's order within the horizon
  stage           TEXT NOT NULL DEFAULT 'planned'
                  CHECK (stage IN ('planned', 'building', 'in_pr', 'merged', 'on_qa', 'qa_verified', 'in_prod',
                                   'cancelled')),  -- v10: derived from runs, PRs, deploys, evidence, releases
  stage_since     TEXT,                        -- v10
  stage_cause     TEXT,                        -- v10: StageCause JSON, what set the stage
  UNIQUE (ext_source, ext_ref)
);
CREATE INDEX IF NOT EXISTS work_parent ON work (parent_id);

-- v26 (LOOM-917): the ids people see. An item keeps the id it was created with in every record and event; `loom work
-- rekey` gives it a label under another key, and the label is what loom shows. Only moved items have rows: one
-- per label other than that first id, `current` on the one shown (none: the first id is shown). A label is never
-- given to another item, so every old label keeps naming its item.
CREATE TABLE IF NOT EXISTS work_label (
  label    TEXT PRIMARY KEY COLLATE NOCASE,
  work_id  TEXT NOT NULL REFERENCES work (id),
  key      TEXT NOT NULL COLLATE NOCASE,
  n        INTEGER NOT NULL,
  at       TEXT NOT NULL,
  current  INTEGER NOT NULL DEFAULT 0 CHECK (current IN (0, 1))
);
CREATE INDEX IF NOT EXISTS work_label_work ON work_label (work_id);
CREATE UNIQUE INDEX IF NOT EXISTS work_label_current ON work_label (work_id) WHERE current = 1;
CREATE INDEX IF NOT EXISTS work_label_key ON work_label (key, n);

CREATE TABLE IF NOT EXISTS work_dep (
  work_id    TEXT NOT NULL REFERENCES work (id),
  blocked_by TEXT NOT NULL REFERENCES work (id),
  PRIMARY KEY (work_id, blocked_by)
);
CREATE INDEX IF NOT EXISTS work_dep_by ON work_dep (blocked_by);

CREATE TABLE IF NOT EXISTS work_domain (
  work_id TEXT NOT NULL REFERENCES work (id),
  domain  TEXT NOT NULL,
  PRIMARY KEY (work_id, domain)
);

CREATE TABLE IF NOT EXISTS proof (
  work_id     TEXT NOT NULL REFERENCES work (id),
  n           INTEGER NOT NULL,             -- 1-based within the work item
  text        TEXT NOT NULL,
  evidence_id TEXT,                         -- projection: latest passing evidence for this proof
  PRIMARY KEY (work_id, n)
);

CREATE TABLE IF NOT EXISTS comment (
  id         TEXT PRIMARY KEY,              -- ULID
  work_id    TEXT NOT NULL REFERENCES work (id),
  actor_id   TEXT NOT NULL,
  body_md    TEXT NOT NULL,
  created_at TEXT NOT NULL,
  edited_at     TEXT,                       -- v5
  deleted_at    TEXT,
  mirror_state  TEXT CHECK (mirror_state IN ('pending', 'posted', 'failed')),
  mirror_target TEXT,                       -- owner/name#N or a PR URL
  mirror_url    TEXT,
  mirror_error  TEXT
);
CREATE INDEX IF NOT EXISTS comment_work ON comment (work_id, created_at);


CREATE TABLE IF NOT EXISTS session (
  id              TEXT PRIMARY KEY,         -- Claude Code session_id
  cwd             TEXT,
  started_at      TEXT NOT NULL,
  last_seen_at    TEXT NOT NULL,            -- liveness, not a projection
  -- projection
  ended_at        TEXT,
  end_reason      TEXT,
  is_orchestrator INTEGER NOT NULL DEFAULT 0,
  name            TEXT,                     -- `loom session name`: what the owner calls it (v3)
  account         TEXT,                     -- v19: the Claude config dir it runs under (`~/.claude-work`)
  rest_since      TEXT,                     -- v19: put to rest by the owner; only direct and owner mail wakes it
  rest_by         TEXT
);

CREATE TABLE IF NOT EXISTS run (
  id              TEXT PRIMARY KEY,         -- ULID
  work_id         TEXT REFERENCES work (id),  -- projection: run.started, run.queued, run.bound
  parent_run_id   TEXT REFERENCES run (id),
  resumes_run_id  TEXT REFERENCES run (id),
  session_id      TEXT,
  agent_id        TEXT UNIQUE,              -- Claude Code subagent id
  actor_id        TEXT NOT NULL,
  kind            TEXT NOT NULL CHECK (kind IN ('session', 'builder', 'reviewer', 'research', 'qa', 'other')),  -- projection: start, queue, bind (v15: research, qa)
  model           TEXT,
  cc_version      TEXT,
  cwd             TEXT,
  branch          TEXT,
  transcript_path TEXT,
  started_at      TEXT NOT NULL,
  last_seen_at    TEXT NOT NULL,            -- liveness, not a projection
  -- projection
  exec_state      TEXT NOT NULL DEFAULT 'running'
                  CHECK (exec_state IN ('queued', 'running', 'validating', 'awaiting_owner', 'stalled',
                                        'completed', 'failed', 'killed', 'interrupted', 'lost')),
  ended_at        TEXT,
  end_reason      TEXT,
  summary         TEXT,
  resumed_by      TEXT,
  tokens_in       INTEGER NOT NULL DEFAULT 0,  -- uncached input (before v9: input plus cache reads and writes)
  tokens_out      INTEGER NOT NULL DEFAULT 0,
  cache_read      INTEGER NOT NULL DEFAULT 0,  -- v9
  cache_write     INTEGER NOT NULL DEFAULT 0,  -- v9
  tokens_exact    INTEGER NOT NULL DEFAULT 0   -- v9: counted from the transcript
);
CREATE INDEX IF NOT EXISTS run_work ON run (work_id, started_at);
CREATE INDEX IF NOT EXISTS run_session ON run (session_id);
CREATE INDEX IF NOT EXISTS run_state ON run (exec_state);

CREATE TABLE IF NOT EXISTS run_domain (
  run_id TEXT NOT NULL REFERENCES run (id),
  domain TEXT NOT NULL,
  PRIMARY KEY (run_id, domain)
);

CREATE TABLE IF NOT EXISTS decision (
  id               TEXT PRIMARY KEY,        -- D-n
  num              INTEGER NOT NULL UNIQUE,
  kind             TEXT NOT NULL CHECK (kind IN ('decision', 'approval', 'review', 'command', 'note', 'task')),  -- v17: task
  what             TEXT NOT NULL,
  ask              TEXT NOT NULL,           -- a task's body: Markdown the owner sends or reads
  unblocks         TEXT NOT NULL,
  options          TEXT NOT NULL DEFAULT '[]',
  gate_for         TEXT CHECK (gate_for IN ('merge', 'release', 'prod', 'done')),
  work_id          TEXT REFERENCES work (id),
  run_id           TEXT REFERENCES run (id),
  asked_by_session TEXT,
  asked_by         TEXT NOT NULL,
  opened_at        TEXT NOT NULL,
  -- projection
  state            TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'answered', 'done', 'dropped')),
  answer           TEXT,
  answered_by      TEXT,
  answered_at      TEXT,
  closed_at        TEXT,
  answered_grant   TEXT,                    -- v4: the full-access grant an agent answered under
  stage            TEXT CHECK (stage IN ('awaiting_review', 'ready')), -- v7: sync-opened gates only
  reviewed_head    TEXT,                    -- v7: the PR head the latest review was for
  answer_from      TEXT                     -- v13: projection, where the answer came from (`AnswerFrom` JSON)
);
CREATE INDEX IF NOT EXISTS decision_work ON decision (work_id, state);

CREATE TABLE IF NOT EXISTS evidence (
  id         TEXT PRIMARY KEY,              -- ULID
  work_id    TEXT NOT NULL REFERENCES work (id),
  run_id     TEXT REFERENCES run (id),
  proof_n    INTEGER,
  kind       TEXT NOT NULL CHECK (kind IN ('test', 'ci', 'review', 'qa_deploy', 'qa_verified', 'release',
                                           'screenshot', 'manual', 'deploy_audit', 'pre_merge_e2e',
                                           'review_eval')),  -- v13: deploy_audit; v18: pre_merge_e2e, review_eval
  revision   TEXT,
  ref        TEXT,
  body_md    TEXT NOT NULL DEFAULT '',
  ok         INTEGER NOT NULL,
  created_by TEXT NOT NULL,
  created_at TEXT NOT NULL,
  flags      TEXT NOT NULL DEFAULT '[]',    -- v13: council flags (fails_without_fix, old_client_compat, ui_rubric)
  superseded_by TEXT                        -- v19: the evidence that replaced this wrong entry; reads skip it
);
CREATE INDEX IF NOT EXISTS evidence_work ON evidence (work_id, created_at);
CREATE INDEX IF NOT EXISTS evidence_kind ON evidence (kind, created_at);  -- v18: review_eval runs

-- Snapshot from `gh` (WI-4 sync); each change also emits an event.
CREATE TABLE IF NOT EXISTS pr (
  url           TEXT PRIMARY KEY,
  repo          TEXT NOT NULL,
  number        INTEGER NOT NULL,
  author_id     TEXT,
  branch        TEXT,
  base          TEXT,                         -- the branch it merges into: main, release, patch-release
  work_id       TEXT REFERENCES work (id),
  title         TEXT,
  state         TEXT NOT NULL CHECK (state IN ('draft', 'open', 'merged', 'closed')),
  review        TEXT NOT NULL DEFAULT 'none'
                CHECK (review IN ('none', 'requested', 'approved', 'changes_requested', 'commented')),
  awaiting      TEXT NOT NULL DEFAULT 'none' CHECK (awaiting IN ('none', 'owner', 'team', 'stale')),
  review_rounds INTEGER NOT NULL DEFAULT 0,
  ci            TEXT NOT NULL DEFAULT 'none' CHECK (ci IN ('none', 'pending', 'success', 'failure')),
  checks        TEXT NOT NULL DEFAULT '[]',
  head_sha      TEXT,
  merge_sha     TEXT,
  opened_at     TEXT,
  merged_at     TEXT,
  synced_at     TEXT NOT NULL,
  detail        TEXT NOT NULL DEFAULT '{}',   -- PrDetail: reviews by whom, requested, mergeable, closing issues (v3)
  UNIQUE (repo, number)
);
CREATE INDEX IF NOT EXISTS pr_work ON pr (work_id);

-- Snapshot (v10): every item a PR delivers. `pr.work_id` is the first; a title, body or branch naming several
-- items ("ITEM-146/140/147") links each.
CREATE TABLE IF NOT EXISTS pr_link (
  pr_url  TEXT NOT NULL REFERENCES pr (url),
  work_id TEXT NOT NULL REFERENCES work (id),
  PRIMARY KEY (pr_url, work_id)
);
CREATE INDEX IF NOT EXISTS pr_link_work ON pr_link (work_id);

-- Snapshot from `gh`: open issues by `[self]` and `[team]`, and issues linked to work.
CREATE TABLE IF NOT EXISTS gh_issue (
  ref        TEXT PRIMARY KEY,              -- owner/name#N
  url        TEXT NOT NULL,
  repo       TEXT NOT NULL,
  number     INTEGER NOT NULL,
  title      TEXT NOT NULL,
  state      TEXT NOT NULL CHECK (state IN ('open', 'closed')),
  author     TEXT,                          -- GitHub login
  assignees  TEXT NOT NULL DEFAULT '[]',
  labels     TEXT NOT NULL DEFAULT '[]',
  work_id    TEXT REFERENCES work (id),
  updated_at TEXT NOT NULL,
  synced_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS gh_issue_work ON gh_issue (work_id);

-- Snapshot from `gh` (v5): the conversation on issues linked to work and on PRs with a work item.
CREATE TABLE IF NOT EXISTS gh_thread (
  id         TEXT PRIMARY KEY,              -- GitHub node id; a commit's oid
  work_id    TEXT REFERENCES work (id),
  parent     TEXT NOT NULL,                 -- owner/name#N or the PR URL
  kind       TEXT NOT NULL CHECK (kind IN ('issue_body', 'issue_comment', 'pr_body', 'pr_comment', 'review',
                                           'review_comment', 'commit')),
  author     TEXT,                          -- GitHub login
  body_md    TEXT NOT NULL DEFAULT '',
  state      TEXT,                          -- a review's state
  path       TEXT,
  line       INTEGER,
  url        TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  synced_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS gh_thread_work ON gh_thread (work_id, created_at);
CREATE INDEX IF NOT EXISTS gh_thread_parent ON gh_thread (parent);

-- Workflow runs on a merged PR's merge commit (its deploys), from `gh`.
CREATE TABLE IF NOT EXISTS deploy (
  id         TEXT PRIMARY KEY,              -- the check suite's node id
  repo       TEXT NOT NULL,                 -- owner/name
  sha        TEXT NOT NULL,
  workflow   TEXT NOT NULL,
  event      TEXT,
  branch     TEXT,                          -- the pushed branch; none for a tag push
  status     TEXT NOT NULL,                 -- queued, in_progress, completed
  conclusion TEXT,
  url        TEXT,
  created_at TEXT,
  updated_at TEXT,
  synced_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS deploy_sha ON deploy (repo, sha);
CREATE INDEX IF NOT EXISTS deploy_url ON deploy (url);  -- v16: a mistake's run

-- The tags that contain a commit, read from the local clone.
CREATE TABLE IF NOT EXISTS commit_tag (
  repo       TEXT NOT NULL,
  sha        TEXT NOT NULL,
  tags       TEXT NOT NULL DEFAULT '[]',
  checked_at TEXT NOT NULL,
  PRIMARY KEY (repo, sha)
);

-- Which live session owns a PR, a work item or a branch: one owner each; a later claim by another session
-- replaces it only once the first has ended or gone silent.
CREATE TABLE IF NOT EXISTS claim (
  kind       TEXT NOT NULL CHECK (kind IN ('pr', 'work', 'branch')),
  target     TEXT NOT NULL,
  session_id TEXT NOT NULL,
  how        TEXT NOT NULL CHECK (how IN ('auto', 'explicit')),
  claimed_at TEXT NOT NULL,
  PRIMARY KEY (kind, target)
);
CREATE INDEX IF NOT EXISTS claim_session ON claim (session_id);

-- A session's claim on a repo, or the paths in it a glob matches (v6): others pushing, opening a PR or merging
-- there get a warning. It lapses 24 h after its session was last alive.
CREATE TABLE IF NOT EXISTS area_claim (
  repo       TEXT NOT NULL,                 -- the GitHub repo name
  glob       TEXT NOT NULL DEFAULT '',      -- '' for the whole repo
  session_id TEXT NOT NULL,
  claimed_at TEXT NOT NULL,
  PRIMARY KEY (repo, glob)
);
CREATE INDEX IF NOT EXISTS area_claim_session ON area_claim (session_id);

-- What a session holds besides its PRs, items and branches (v15, LOOM-200): a topic it is on, a migration number or
-- port it reserved, a long-lived process it runs. Operational state like claims; `hold.set` and `hold.released` record
-- each change. A live migration number, port or process is held once.
CREATE TABLE IF NOT EXISTS hold (
  num          INTEGER PRIMARY KEY,         -- H-<num>
  kind         TEXT NOT NULL CHECK (kind IN ('topic', 'migration', 'port', 'process')),
  repo         TEXT,                        -- a migration's GitHub repo name
  value        TEXT NOT NULL,               -- topic text, migration number, port, pid
  label        TEXT,
  session_id   TEXT,
  run_id       TEXT,
  work_id      TEXT,
  branch       TEXT,
  host         TEXT,
  held_at      TEXT NOT NULL,
  released_at  TEXT,
  released_why TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS hold_once ON hold (kind, coalesce(repo, ''), value)
  WHERE released_at IS NULL AND kind != 'topic';
CREATE INDEX IF NOT EXISTS hold_live ON hold (kind) WHERE released_at IS NULL;

-- GitHub issues the owner linked to a work item; loom writes back to them (and only them) when it is done
-- or released.
CREATE TABLE IF NOT EXISTS issue_link (
  work_id   TEXT NOT NULL REFERENCES work (id),
  ref       TEXT NOT NULL,                  -- owner/name#N
  linked_by TEXT NOT NULL,
  linked_at TEXT NOT NULL,
  written   TEXT,                           -- the last state written back: done, released
  PRIMARY KEY (work_id, ref)
);

CREATE TABLE IF NOT EXISTS release (
  id          TEXT PRIMARY KEY,             -- REL-n
  num         INTEGER NOT NULL UNIQUE,
  tags        TEXT NOT NULL,                -- JSON object {"cm": "v0.1.18"}
  recorded_at TEXT NOT NULL,
  verified_at TEXT,
  merged_into TEXT,                         -- v9: `release merge`: a duplicate folded into this release
  rollback    TEXT NOT NULL DEFAULT '{}'    -- v18: {"cm": {"prev": "rel-v0.1.17", "steps": [...]}} from [rollback]
);

CREATE TABLE IF NOT EXISTS release_work (
  release_id TEXT NOT NULL REFERENCES release (id),
  work_id    TEXT NOT NULL REFERENCES work (id),
  PRIMARY KEY (release_id, work_id)
);

-- Operational state, not events: leases and samples.
CREATE TABLE IF NOT EXISTS lock (
  domain      TEXT PRIMARY KEY,
  run_id      TEXT,
  pid         INTEGER NOT NULL,             -- the `loom lock run` process
  child_pid   INTEGER,                      -- its command, leader of its own process group
  host        TEXT NOT NULL,
  command     TEXT,
  acquired_at TEXT NOT NULL,
  lease_until TEXT NOT NULL,
  pr          TEXT                          -- v18: `qa borrow`: the PR the slot is lent to, held by lease alone
);

-- v20: each sample names its Claude account (the config dir's name; '' unknown), so one account's usage never
-- stops another's builders.
CREATE TABLE IF NOT EXISTS usage_sample (
  ts        TEXT NOT NULL,
  window    TEXT NOT NULL,                  -- "seven_day", "five_hour"
  pct       REAL NOT NULL,
  resets_at TEXT,
  account   TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (account, window, ts)
);
CREATE INDEX IF NOT EXISTS usage_sample_window ON usage_sample (window, ts);

-- v8: what went wrong, for fixing repos, instructions, skills and tooling. A row is facts and pointers: what a hook
-- saw (provenance observed), or what a person or an agent wrote (human, agent_claim). Never a transcript copy or
-- model text: transcript_path and transcript_ref point into the local transcript.
-- v16 (LOOM-201): code_defect and flaky_test kinds, the outcome derived from the facts, the class, the PR that caused
-- it, its files, and whether it leaked through an enforced class.
CREATE TABLE IF NOT EXISTS mistake (
  id              TEXT PRIMARY KEY,         -- MK-n
  num             INTEGER NOT NULL UNIQUE,
  kind            TEXT NOT NULL CHECK (kind IN ('tool_error', 'wrong_tool', 'hallucination', 'wrong_direction',
                                               'instruction_conflict', 'context_overload', 'process_skip',
                                               'code_defect', 'flaky_test', 'other')),
  provenance      TEXT NOT NULL CHECK (provenance IN ('observed', 'human', 'agent_claim')),
  signal          TEXT,                     -- what made a hook record it: loom_guard, permission_denied, ...
  at              TEXT NOT NULL,            -- when it happened
  recorded_at     TEXT NOT NULL,
  recorded_by     TEXT NOT NULL,
  session_id      TEXT,
  run_id          TEXT,
  agent_id        TEXT,
  work_id         TEXT,
  repo            TEXT,
  cwd             TEXT,
  git_head        TEXT,
  git_branch      TEXT,
  tool            TEXT,
  tool_input      TEXT,                     -- JSON, secrets masked, at most 4 KB
  exit_code       INTEGER,
  is_error        INTEGER,
  error_text      TEXT,                     -- at most 4 KB, lines that look like a credential withheld
  loaded          TEXT NOT NULL DEFAULT '[]',  -- instruction files and skills the session had loaded
  context_tokens  INTEGER,                  -- the session's context at that moment, from the transcript's usage
  transcript_path TEXT,
  transcript_ref  TEXT,                     -- the tool_use id (and line) in that transcript
  detected_by     TEXT CHECK (detected_by IN ('owner', 'reviewer', 'ci', 'hook', 'self')),
  fix_ref         TEXT,                     -- a commit, PR or file
  impact_ref      TEXT,                     -- a run, PR, release, evidence or URL
  dedupe          TEXT UNIQUE,
  outcome         TEXT NOT NULL CHECK (outcome IN ('prevented', 'caught_before_merge', 'escaped')),
  class_id        TEXT REFERENCES mistake_class (id),
  caused_by       TEXT,                     -- the merged PR that brought it in
  files           TEXT NOT NULL DEFAULT '[]',
  leak            INTEGER NOT NULL DEFAULT 0 CHECK (leak IN (0, 1)),
  should_catch_at TEXT,                     -- the earliest [[layer]] that could have caught it (correct pass)
  source          TEXT CHECK (source IN ('loom_guard', 'harness', 'repeated_failure'))  -- v24; none: loom's
);
CREATE INDEX IF NOT EXISTS mistake_at ON mistake (at);
CREATE INDEX IF NOT EXISTS mistake_outcome ON mistake (outcome, at);
CREATE INDEX IF NOT EXISTS mistake_class_of ON mistake (class_id, at) WHERE class_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS mistake_note (
  mistake_id TEXT NOT NULL REFERENCES mistake (id),
  n          INTEGER NOT NULL,
  provenance TEXT NOT NULL CHECK (provenance IN ('human', 'agent_claim')),
  actor_id   TEXT NOT NULL,
  at         TEXT NOT NULL,
  text       TEXT NOT NULL,
  PRIMARY KEY (mistake_id, n)
);
-- v16 (LOOM-201): mistakes that are the same failure, and how that failure is made impossible. `level` is the
-- enforcement in place, `min_level` the lowest a new one may take once one leaked. The repeat rule opens `work_id`
-- once per class.
CREATE TABLE IF NOT EXISTS mistake_class (
  id              TEXT PRIMARY KEY,         -- MC-n
  num             INTEGER NOT NULL UNIQUE,
  title           TEXT NOT NULL,
  kind            TEXT NOT NULL CHECK (kind IN ('tool_error', 'wrong_tool', 'hallucination', 'wrong_direction',
                                               'instruction_conflict', 'context_overload', 'process_skip',
                                               'code_defect', 'flaky_test', 'other')),
  repo            TEXT,
  scope           TEXT,                     -- an area or a path glob
  rule            TEXT UNIQUE,              -- the exact key hook-observed mistakes join by
  level           TEXT NOT NULL DEFAULT 'none' CHECK (level IN ('architecture', 'type', 'lint', 'test', 'hook',
                                                                'skill', 'doc', 'none')),
  min_level       TEXT NOT NULL DEFAULT 'none' CHECK (min_level IN ('architecture', 'type', 'lint', 'test', 'hook',
                                                                    'skill', 'doc', 'none')),
  enforcement_ref TEXT,
  proven_by       TEXT,                     -- MK-n the check fails on
  enforced_at     TEXT,                     -- a mistake that happened after it is a leak
  status          TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'enforced', 'retired')),
  work_id         TEXT,
  created_by      TEXT NOT NULL,
  created_at      TEXT NOT NULL,
  updated_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS mistake_class_repo ON mistake_class (repo, status);

-- v16: review findings. A blocker or should needs a repro (else it is stored as a nit); a rerun on the reviewed head
-- settles it: failing there it can be fixed, passing it is unproven. A pre-existing one never blocks and links to an
-- item or a class.
CREATE TABLE IF NOT EXISTS finding (
  id          TEXT PRIMARY KEY,             -- F-n
  num         INTEGER NOT NULL UNIQUE,
  pr_url      TEXT NOT NULL,
  head        TEXT,
  severity    TEXT NOT NULL CHECK (severity IN ('blocker', 'should', 'nit', 'pre_existing')),
  asked       TEXT NOT NULL CHECK (asked IN ('blocker', 'should', 'nit', 'pre_existing')),
  title       TEXT NOT NULL,
  bug_class   TEXT,                         -- MC-n or a short name
  link        TEXT,                         -- a pre-existing finding's item (ITEM-n) or class (MC-n)
  repro       TEXT,
  files       TEXT NOT NULL DEFAULT '[]',
  reviewer    TEXT,
  tokens      INTEGER,                      -- the review's tokens, when reported
  run_id      TEXT,
  outcome     TEXT NOT NULL DEFAULT 'open'
              CHECK (outcome IN ('open', 'fixed', 'declined', 'unproven', 'dup', 'intentional', 'didnt_matter')),
  rerun_ref   TEXT,
  rerun_exit  INTEGER,
  mistake_id  TEXT REFERENCES mistake (id),
  created_by  TEXT NOT NULL,
  created_at  TEXT NOT NULL,
  resolved_at TEXT,
  CHECK (severity NOT IN ('blocker', 'should') OR repro IS NOT NULL),
  CHECK (severity != 'pre_existing' OR link IS NOT NULL)
);
CREATE INDEX IF NOT EXISTS finding_pr ON finding (pr_url, created_at);
CREATE INDEX IF NOT EXISTS finding_severity ON finding (severity, outcome);

-- v16: flaky tests, one per repo and test (or workflow when only that is known), and each run that failed and then
-- passed on a rerun of the same commit.
CREATE TABLE IF NOT EXISTS flake (
  num        INTEGER PRIMARY KEY,           -- FL-n
  repo       TEXT NOT NULL,
  test       TEXT NOT NULL,
  status     TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'quarantined', 'fixed')),
  quarantine_ref TEXT,                      -- what keeps it out of the blocking run
  fix_ref    TEXT,
  work_id    TEXT,
  created_at TEXT NOT NULL,
  UNIQUE (repo, test)
);
CREATE TABLE IF NOT EXISTS flake_hit (
  flake_num   INTEGER NOT NULL REFERENCES flake (num),
  run_ref     TEXT NOT NULL,
  sha         TEXT,
  at          TEXT NOT NULL,
  provenance  TEXT NOT NULL CHECK (provenance IN ('observed', 'human', 'agent_claim')),
  recorded_by TEXT NOT NULL,
  PRIMARY KEY (flake_num, run_ref)
);

-- Projection (v11): the activity feed, one row per line a person reads (commits pushed, a PR's life, CI on a PR
-- head, a prod deploy, a release, a stage change, evidence, a decision, a room highlight). `domain::feed` writes it
-- from events; `loom rebuild` recreates it. Facts that belong to a line already shown (a merge's QA deploy, more
-- commits on a push) update that row: `upd_seq` is the last event that did.
CREATE TABLE IF NOT EXISTS feed (
  id         TEXT PRIMARY KEY,              -- pr:<url>:merged, ci:<url>:<head>:<state>, push:<seq>, stage:<seq>, ...
  at         TEXT NOT NULL,                 -- when it happened (GitHub's time for synced facts)
  seq        INTEGER NOT NULL,
  upd_seq    INTEGER NOT NULL,
  kind       TEXT NOT NULL CHECK (kind IN ('push', 'pr', 'ci', 'deploy', 'release', 'stage', 'evidence',
                                           'decision', 'room')),
  verb       TEXT NOT NULL,
  repo       TEXT,                          -- owner/name
  branch     TEXT,
  pr_url     TEXT,
  person     TEXT,                          -- the person it is attributed to (`ops::people`)
  actor_id   TEXT NOT NULL,
  session_id TEXT,
  run_id     TEXT,
  outcome    TEXT,
  data       TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS feed_at ON feed (at, id);
CREATE INDEX IF NOT EXISTS feed_repo ON feed (repo, at);
CREATE INDEX IF NOT EXISTS feed_person ON feed (person, at);
CREATE INDEX IF NOT EXISTS feed_session ON feed (session_id, at);
CREATE INDEX IF NOT EXISTS feed_kind ON feed (kind, at);
CREATE INDEX IF NOT EXISTS feed_branch ON feed (branch, at);
CREATE TABLE IF NOT EXISTS feed_work (
  feed_id TEXT NOT NULL REFERENCES feed (id),
  work_id TEXT NOT NULL,
  PRIMARY KEY (feed_id, work_id)
);
CREATE INDEX IF NOT EXISTS feed_work_by ON feed_work (work_id);

CREATE TABLE IF NOT EXISTS event (
  seq          INTEGER PRIMARY KEY AUTOINCREMENT,  -- the SSE cursor; never reused
  id           TEXT NOT NULL UNIQUE,               -- ULID
  ts           TEXT NOT NULL,
  type         TEXT NOT NULL,
  actor_id     TEXT NOT NULL,
  session_id   TEXT,
  run_id       TEXT,
  work_id      TEXT,
  decision_id  TEXT,
  subject      TEXT,
  outcome      TEXT,
  data         TEXT NOT NULL DEFAULT '{}',
  source       TEXT NOT NULL CHECK (source IN ('cli', 'hook', 'ui', 'sync', 'import')),
  notify       INTEGER NOT NULL DEFAULT 0,         -- an owner-inbox item
  to_session   TEXT,
  delivered_at TEXT,
  dedupe       TEXT UNIQUE
);
CREATE INDEX IF NOT EXISTS event_work ON event (work_id, seq);
CREATE INDEX IF NOT EXISTS event_work_type ON event (work_id, type, seq);
CREATE INDEX IF NOT EXISTS event_run ON event (run_id, seq);
CREATE INDEX IF NOT EXISTS event_type ON event (type, ts);
CREATE INDEX IF NOT EXISTS event_inbox ON event (to_session, seq) WHERE notify = 1 AND delivered_at IS NULL;
-- v20 (LOOM-561, `loom bench board`): the board's per-session reads (session cards, room members, a session's
-- inbox), a decision's trail and "the latest event of a kind" each scanned the log.
CREATE INDEX IF NOT EXISTS event_session ON event (session_id, seq) WHERE session_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS event_to_session ON event (to_session, seq) WHERE notify = 1;
CREATE INDEX IF NOT EXISTS event_decision ON event (decision_id, seq) WHERE decision_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS event_type_seq ON event (type, seq);
-- v21 (LOOM-566): a session's events in a time window (its card's signs, the room's view of it) read only that
-- window; by (session_id, seq) the read walked the session's whole history to the first event.
CREATE INDEX IF NOT EXISTS event_session_ts ON event (session_id, ts) WHERE session_id IS NOT NULL;
-- v23 (LOOM-572): "a session's newest event of a kind" (how to resume it, on Now, Home and the room) walked the
-- session's whole history row by row when it had none; by (session, type) it is one index seek.
CREATE INDEX IF NOT EXISTS event_session_type ON event (session_id, type, seq) WHERE session_id IS NOT NULL;
-- v25 (LOOM-901): replies to one message (`room wait`, `loom wait reply`, a request's status) by their target; by type
-- the read walked every message since the one asked about.
CREATE INDEX IF NOT EXISTS event_reply_to ON event (json_extract(data, '$.reply_to'), seq)
  WHERE json_extract(data, '$.reply_to') IS NOT NULL;
-- v27 (claims before edits; v26 is the project keys'): one file's claim events (its reservations and their
-- generation, read on every edit the claims judge) by their subject; by type the read walked every claim event of the
-- kind and sorted it. Claim events only: on a real store most subjects are commands (`tool.bash`), and an index of
-- every subject was 155 MB of a 777 MB database. A read uses it when it carries the same `type GLOB 'claim.*'` term
-- (`event_sql`).
CREATE INDEX IF NOT EXISTS event_claim_subject ON event (subject, seq) WHERE type GLOB 'claim.*';
-- v12 search (LOOM-158): a derived cache, rebuilt by `loom search reindex`; `loom rebuild` leaves it alone.
-- One doc per thing a click opens; its chunks are the FTS rows. Owner prompts, final answers and subagent
-- reports keep their (masked) text; doc sections keep only where they are in the file.
CREATE TABLE IF NOT EXISTS search_doc (
  id         INTEGER PRIMARY KEY,
  key        TEXT NOT NULL UNIQUE,  -- 'work:ITEM-12', 'msg:M-46735', 'prompt:<session>:<line>', 'doc:<path>#<anchor>'
  kind       TEXT NOT NULL,         -- item|handoff|comment|evidence|decision|mistake|pr|commit|message|session|prompt|answer|report|doc
  target     TEXT NOT NULL,         -- what a click opens
  title      TEXT NOT NULL,
  work_id    TEXT,
  session_id TEXT,
  repo       TEXT,
  actor_id   TEXT,
  at         TEXT NOT NULL,
  hash       TEXT NOT NULL          -- sha256 of the indexed text; unchanged is skipped
);
CREATE INDEX IF NOT EXISTS search_doc_work ON search_doc (work_id);
CREATE INDEX IF NOT EXISTS search_doc_kind ON search_doc (kind, at);
CREATE TABLE IF NOT EXISTS search_chunk (
  id       INTEGER PRIMARY KEY,     -- the search_fts rowid
  doc_id   INTEGER NOT NULL REFERENCES search_doc (id) ON DELETE CASCADE,
  n        INTEGER NOT NULL,
  text     TEXT,                    -- masked; NULL for doc sections (read from the file when shown)
  src_line INTEGER,                 -- byte offset of the transcript line, or of the doc section
  src_from INTEGER,                 -- the chunk's byte range: in the stored (masked) text, or in the doc file
  src_len  INTEGER,
  emb      BLOB                     -- chunk 2: 384 x f32, L2-normalised; NULL = not embedded
);
CREATE INDEX IF NOT EXISTS search_chunk_doc ON search_chunk (doc_id);
CREATE INDEX IF NOT EXISTS search_chunk_todo ON search_chunk (id) WHERE emb IS NULL;
CREATE VIRTUAL TABLE IF NOT EXISTS search_fts USING fts5 (
  title, body, content = '', contentless_delete = 1, tokenize = 'unicode61 remove_diacritics 2');
CREATE VIRTUAL TABLE IF NOT EXISTS search_vocab USING fts5vocab (search_fts, 'row');
CREATE TABLE IF NOT EXISTS search_ref (
  ref    TEXT NOT NULL,             -- ITEM-n, D-n, M-n, MK-n, REL-n, repo#n, a commit sha, a session id
  doc_id INTEGER NOT NULL REFERENCES search_doc (id) ON DELETE CASCADE,
  PRIMARY KEY (ref, doc_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS search_ref_doc ON search_ref (doc_id);
-- Files the indexer reads: read up to done_off (done_line lines); size and mtime say whether to look again.
CREATE TABLE IF NOT EXISTS search_source (
  path      TEXT PRIMARY KEY,
  size      INTEGER NOT NULL,
  mtime     TEXT NOT NULL,
  done_off  INTEGER NOT NULL,
  done_line INTEGER NOT NULL DEFAULT 0
);
-- Chunk 2: the owner's board searches (30 days, queries only, never indexed or exported).
CREATE TABLE IF NOT EXISTS search_log (
  at           TEXT NOT NULL,
  query        TEXT NOT NULL,
  results      INTEGER NOT NULL,
  clicked_rank INTEGER,
  ms_to_click  INTEGER,
  rephrased    INTEGER NOT NULL DEFAULT 0
);

-- v19: owner rules as data (`loom rule`). The owner's words stay verbatim in `source`; a rule an agent recorded is
-- `proposed` until the owner confirms it, and only an active rule answers a question or passes a gate.
CREATE TABLE IF NOT EXISTS rule (
  num           INTEGER PRIMARY KEY,        -- R-<num>
  status        TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('proposed', 'active', 'retired')),
  scope         TEXT NOT NULL DEFAULT 'all', -- all | loom | repo:<key>
  text          TEXT NOT NULL,
  source        TEXT NOT NULL,
  when_words    TEXT NOT NULL DEFAULT '[]', -- words a question must contain for `answer` to answer it
  answer        TEXT,
  gate          TEXT CHECK (gate IN ('merge', 'release', 'prod', 'done')),
  added_by      TEXT NOT NULL,
  added_session TEXT,
  added_at      TEXT NOT NULL,
  confirmed_by  TEXT,
  confirmed_at  TEXT,
  retired_at    TEXT,
  retired_why   TEXT
);

-- v19: mail for a name or role no live session has yet; it moves to the session that takes the name.
CREATE TABLE IF NOT EXISTS mailbox (
  seq     INTEGER PRIMARY KEY,              -- the msg.received event
  name    TEXT NOT NULL COLLATE NOCASE,
  held_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS mailbox_name ON mailbox (name);

-- v19: the heavy scheduler's queue (one row per waiting `lock run`) and its results by exact tree.
CREATE TABLE IF NOT EXISTS lock_wait (
  domain     TEXT NOT NULL,
  pid        INTEGER NOT NULL,
  host       TEXT NOT NULL,
  run_id     TEXT,
  session_id TEXT,
  priority   INTEGER NOT NULL DEFAULT 0,    -- 1: release-blocking
  command    TEXT,
  queued_at  TEXT NOT NULL,
  seen_at    TEXT NOT NULL,
  PRIMARY KEY (domain, pid, host)
);
CREATE TABLE IF NOT EXISTS run_cache (
  key      TEXT PRIMARY KEY,                -- sha256 of the worktree, directory, tree, command and test env
  tree     TEXT NOT NULL,
  command  TEXT NOT NULL,
  dir      TEXT NOT NULL,
  ms       INTEGER NOT NULL,
  at       TEXT NOT NULL
);

-- v22 (LOOM-574): rollups, kept in the same write as each event (`store::insert_event`, rules in `domain::rollup`), so
-- the board reads a few rows instead of walking the log. `loom rollup rebuild` recomputes them from the log and
-- `loom rollup check` says whether that gives the same rows. None of them is a source of truth.
-- Each item's newest event, and its newest act by an agent or a person (no sync, import, usage or derived state).
CREATE TABLE IF NOT EXISTS work_activity (
  work_id     TEXT PRIMARY KEY,
  touched_seq INTEGER NOT NULL,
  touched_at  TEXT NOT NULL,
  acted_seq   INTEGER,
  acted_at    TEXT,
  -- v23 (LOOM-572): its newest fact (`truth::FACT_KINDS` less echoes), the board's "last fact" on every card.
  fact_seq    INTEGER
) WITHOUT ROWID;
-- Each run's newest event, newest action (a command, an edit, a commit, a push, a worktree) and newest event about
-- the work: what a room member is doing, without reading its tail.
CREATE TABLE IF NOT EXISTS run_activity (
  run_id        TEXT PRIMARY KEY,
  last_seq      INTEGER NOT NULL,
  last_at       TEXT NOT NULL,
  action_at     TEXT,
  doing_seq     INTEGER,
  doing_kind    TEXT,
  doing_subject TEXT
) WITHOUT ROWID;
-- Counts per UTC day for an item, a session, or the whole log (`key` '').
CREATE TABLE IF NOT EXISTS activity_day (
  day        TEXT NOT NULL,                 -- YYYY-MM-DD
  scope      TEXT NOT NULL CHECK (scope IN ('all', 'item', 'session')),
  key        TEXT NOT NULL,
  events     INTEGER NOT NULL DEFAULT 0,
  tools      INTEGER NOT NULL DEFAULT 0,
  tool_fails INTEGER NOT NULL DEFAULT 0,
  tests      INTEGER NOT NULL DEFAULT 0,
  test_fails INTEGER NOT NULL DEFAULT 0,
  commits    INTEGER NOT NULL DEFAULT 0,
  messages   INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (scope, key, day)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS activity_day_by_day ON activity_day (scope, day);
-- When each item first and last reached each stage: cycle times, weekly flow and aging work come from here.
CREATE TABLE IF NOT EXISTS stage_fact (
  work_id  TEXT NOT NULL,
  stage    TEXT NOT NULL,
  first_at TEXT NOT NULL,
  last_at  TEXT NOT NULL,
  times    INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (work_id, stage)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS stage_fact_first ON stage_fact (stage, first_at);
-- Every stage change as four columns (`work.stage_changed`'s item, time, from and to): flow, cycle times and the
-- weekly counts read these instead of the events' JSON.
CREATE TABLE IF NOT EXISTS stage_change (
  seq        INTEGER PRIMARY KEY,
  work_id    TEXT NOT NULL,
  at         TEXT NOT NULL,
  from_stage TEXT NOT NULL,
  to_stage   TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS stage_change_work ON stage_change (work_id, seq);
-- Covering reads for the board's hot lists: recent answers (answer conflicts), PRs by state.
CREATE INDEX IF NOT EXISTS decision_answered ON decision (answered_at) WHERE answered_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS pr_state ON pr (state);
-- Room messages not yet put in any context, per session, addressed agent ('' for the main agent) and whether the
-- session sent it itself: a member's unread count is a few of these rows.
CREATE TABLE IF NOT EXISTS inbox_count (
  session_id TEXT NOT NULL,
  to_agent   TEXT NOT NULL,
  from_self  INTEGER NOT NULL,
  n          INTEGER NOT NULL,
  PRIMARY KEY (session_id, to_agent, from_self)
) WITHOUT ROWID;
-- v28: each session's desk on the room map: a lot's centre in metres, keyed by handle so a resumed session keeps it.
-- Operational state like claims; the `room.desk_*` events record each change. `seen_at`: its session last in the room.
CREATE TABLE IF NOT EXISTS room_desks (
  handle    TEXT PRIMARY KEY COLLATE NOCASE,
  x         REAL NOT NULL,
  z         REAL NOT NULL,
  pinned    INTEGER NOT NULL DEFAULT 0,
  pinned_by TEXT,
  pinned_at TEXT,
  placed_at TEXT NOT NULL,
  seen_at   TEXT NOT NULL
);
-- v29: the town. `resident`, `law` and `yard_plot` are projections (`loom rebuild` recreates them); `delivery` is
-- operational, one row per letter and recipient.
CREATE TABLE IF NOT EXISTS resident (
  id         TEXT PRIMARY KEY,                     -- projection: a_<agent id> or s_<session id>
  kind       TEXT NOT NULL CHECK (kind IN ('session', 'helper')),
  name       TEXT NOT NULL COLLATE NOCASE,         -- the given name, unique among the living
  full_name  TEXT NOT NULL UNIQUE COLLATE NOCASE,  -- never used twice
  session_id TEXT NOT NULL,
  agent_id   TEXT UNIQUE,
  role       TEXT,
  handle     TEXT NOT NULL COLLATE NOCASE,         -- the handle it had when named: an alias forever
  born_at    TEXT NOT NULL,
  seq        INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS resident_name ON resident (name);
CREATE INDEX IF NOT EXISTS resident_session ON resident (session_id);
CREATE INDEX IF NOT EXISTS resident_handle ON resident (handle);
CREATE TABLE IF NOT EXISTS delivery (
  msg        TEXT NOT NULL,                        -- M-n
  member     TEXT NOT NULL,                        -- session, or session/agent
  state      TEXT NOT NULL CHECK (state IN ('queued', 'offered', 'confirmed', 'answered', 'held', 'parked',
                                            'proxied', 'returned')),
  at         TEXT NOT NULL,
  via        TEXT,
  resent     INTEGER NOT NULL DEFAULT 0,           -- sent again once, after the transcript showed it missing
  PRIMARY KEY (msg, member)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS delivery_member ON delivery (member, state);
CREATE TABLE IF NOT EXISTS law (
  id         TEXT PRIMARY KEY,                     -- projection: L-n
  kind       TEXT NOT NULL,                        -- the kind of ask it grants, as `town::law::Kind` writes it
  label      TEXT NOT NULL,
  made_at    TEXT NOT NULL,
  made_by    TEXT NOT NULL,
  answers    TEXT NOT NULL DEFAULT '[]',           -- the decisions it answered when made
  revoked_at TEXT,
  revoked_by TEXT,
  seq        INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS yard_plot (
  id         TEXT PRIMARY KEY,                     -- projection: Y-n
  repo       TEXT NOT NULL,
  branch     TEXT NOT NULL,
  session_id TEXT NOT NULL,
  agent_id   TEXT,
  opened_at  TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  state      TEXT NOT NULL CHECK (state IN ('open', 'archived', 'promoted')),
  closed_at  TEXT,
  why        TEXT,
  work_id    TEXT,
  seq        INTEGER NOT NULL,
  UNIQUE (repo, branch)
);
-- Words of room messages and item history (titles, bodies, comments, decisions, evidence, handoffs), by event seq.
CREATE VIRTUAL TABLE IF NOT EXISTS event_fts USING fts5 (
  text, content = '', contentless_delete = 1, tokenize = 'unicode61 remove_diacritics 2');
-- Reserved and empty: nothing archives, every event keeps its subject and data (review PR #106 r1 D-S2). A rebuild
-- reads it back if a later version fills it.
CREATE TABLE IF NOT EXISTS event_archive (
  seq     INTEGER PRIMARY KEY,
  subject TEXT,
  data    TEXT NOT NULL
);
