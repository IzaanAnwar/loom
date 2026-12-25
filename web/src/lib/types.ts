// The JSON shapes of loom's /api (Rust: src/domain/model.rs, src/domain/input.rs; examples in fixtures/api).

export type WorkState = 'backlog' | 'todo' | 'in_progress' | 'in_review' | 'done' | 'cancelled';
/** Where an item really is, derived from runs, PRs, deploys, evidence, releases and installs (LOOM-196). */
export type Stage = 'planned' | 'building' | 'in_pr' | 'merged' | 'on_qa' | 'qa_verified' | 'in_prod' | 'cancelled';
export const STAGES: Stage[] = ['planned', 'building', 'in_pr', 'merged', 'on_qa', 'qa_verified', 'in_prod'];
export type Source = 'cli' | 'hook' | 'ui' | 'sync' | 'import';
/** What set an item's stage; an owner's move says who, from where and why. */
export interface StageCause {
  seq: number;
  kind: string;
  actor: string;
  source: Source;
  session?: string;
  reason?: string;
  accepted?: boolean;
  overrides?: boolean;
  via?: string;
  imported?: WorkState;
}
export type ExecState =
  | 'lost'
  | 'failed'
  | 'stalled'
  | 'interrupted'
  | 'awaiting_owner'
  | 'queued'
  | 'validating'
  | 'running'
  | 'killed'
  | 'completed';
export type WorkType = 'feature' | 'bug' | 'chore' | 'test' | 'docs' | 'ops';
export type Priority = 'urgent' | 'high' | 'medium' | 'low' | 'none';
export type Risk = 'low' | 'medium' | 'high' | 'critical';
export type RunKind = 'session' | 'builder' | 'reviewer' | 'research' | 'qa' | 'other';
export type DecisionKind = 'decision' | 'approval' | 'review' | 'command' | 'note' | 'task';
export type DecisionState = 'open' | 'answered' | 'done' | 'dropped';
export type GateFor = 'merge' | 'release' | 'prod' | 'done';
export type PrState = 'draft' | 'open' | 'merged' | 'closed';
export type PrReview = 'none' | 'requested' | 'approved' | 'changes_requested' | 'commented';
export type CiState = 'none' | 'pending' | 'success' | 'failure';
export type LimitStatus = 'ok' | 'full' | 'warn' | 'unknown';
/** now: the board and `loom next`; next and later: the Planned page. In progress or further is always now. */
export type Horizon = 'now' | 'next' | 'later';
export const HORIZONS: Horizon[] = ['now', 'next', 'later'];

export const WORK_STATES: WorkState[] = ['backlog', 'todo', 'in_progress', 'in_review', 'done'];
export const WORK_TYPES: WorkType[] = ['feature', 'bug', 'chore', 'test', 'docs', 'ops'];
export const PRIORITIES: Priority[] = ['urgent', 'high', 'medium', 'low', 'none'];
export const RISKS: Risk[] = ['low', 'medium', 'high', 'critical'];

export type BlockReason =
  | { kind: 'dep'; work_id: string; state: WorkState; stage?: Stage }
  | { kind: 'gate'; decision_id: string; gate_for: GateFor }
  | { kind: 'note'; text: string }
  | { kind: 'after'; work_id: string; stage?: Stage };

export interface ExecSummary {
  worst: ExecState | null;
  counts: Partial<Record<ExecState, number>>;
}

export interface Work {
  id: string;
  title: string;
  body_md?: string;
  type: WorkType;
  repo: string | null;
  areas: string[];
  priority: Priority;
  risk: Risk;
  parent_id: string | null;
  accountable_id: string | null;
  created_by: string;
  created_at: string;
  ext_source: string | null;
  ext_ref: string | null;
  state: WorkState;
  /** The derived stage; `state` is its coarse form. */
  stage: Stage;
  stage_since: string | null;
  stage_cause?: StageCause;
  horizon: Horizon;
  /** The owner's order within the horizon (lower first). */
  plan_rank?: number;
  state_since: string | null;
  overridden: boolean;
  block_note: string | null;
  blocked: boolean;
  blocked_reasons: BlockReason[];
  exec_summary: ExecSummary;
  released_in: string | null;
}

export interface PrChip {
  url: string;
  number: number;
  state: PrState;
  ci: CiState;
  review: PrReview;
  review_rounds: number;
}

export interface WorkCard extends Work {
  proofs_done: number;
  proofs_total: number;
  decisions_open: number;
  gates_open: number;
  gates_waiting: number;
  prs: PrChip[];
  conflicts: string[];
  /** The live session that owns the item (board only). */
  owner?: Owner;
  /** Sessions and subagents working on it now, from their own facts (board only). */
  worked_by?: string[];
  /** The item's newest event (board and Planned). */
  touched_at?: string;
  /** Planned and untouched for 60 days. */
  stale?: boolean;
  /** The newest act by an agent or a person: sync and usage left out. */
  acted_at?: string;
  /** Hours since its newest fact, when the truth check found it stale: the one staleness rule. */
  stale_hours?: number;
  /** LOOM-585: a report said the tests pass with no passing test run recorded since: its words. */
  claimed_unproven?: string;
  /** LOOM-585: a commit deleted assertions or skipped tests in a test file: the first finding. */
  tests_weakened?: string;
  /** LOOM-447: branches pushed for it that no PR carries yet. */
  pushed?: { branch: string; repo: string | null; at: string; commits: number }[];
  /** In PR: its review rounds. */
  round?: number;
  /** In prod with no passing QA verification. */
  unverified?: boolean;
  /** Building with nothing running, and its newest handoff or run says paused. */
  paused?: boolean;
  /** An imported state nothing in loom backs: it needs a look. */
  frozen?: WorkState;
  /** What blocks it, in the words every surface prints (board only). */
  blocked_why?: string;
  /** LOOM-645: how a finished item ended: "Done · in prod (REL-3)", "In prod · awaiting verification". */
  finish?: string;
  /** LOOM-645: what carried a finished item: "by app#12", "no PR of its own: done under ITEM-9". */
  carried_by?: string;
  /** LOOM-645: its newest fact in words and when (board only). */
  last_fact?: { text: string; at: string };
  /** LOOM-645: quiet as Home counts it (Now horizon, unfinished, nothing running, no fact for 3 days): board only. */
  quiet?: boolean;
  /** LOOM-645: a parent's children's PRs, apart from its own `prs` so none counts twice (board only). */
  child_prs?: PrChip[];
}

export interface Event {
  seq: number;
  id: string;
  ts: string;
  type: string;
  actor_id: string;
  session_id: string | null;
  run_id: string | null;
  work_id: string | null;
  decision_id: string | null;
  subject: string | null;
  outcome: string | null;
  data: Record<string, unknown>;
  source: string;
  notify: boolean;
  to_session: string | null;
  delivered_at: string | null;
  dedupe: string | null;
}

export interface Run {
  id: string;
  work_id: string | null;
  parent_run_id: string | null;
  resumes_run_id: string | null;
  session_id: string | null;
  agent_id: string | null;
  actor_id: string;
  kind: RunKind;
  model: string | null;
  cc_version: string | null;
  cwd: string | null;
  branch: string | null;
  transcript_path: string | null;
  started_at: string;
  last_seen_at: string;
  exec_state: ExecState;
  ended_at: string | null;
  end_reason: string | null;
  summary: string | null;
  resumed_by: string | null;
  /** Uncached input; cache reads and writes are counted apart. */
  tokens_in: number;
  tokens_out: number;
  cache_read: number;
  cache_write: number;
  /** Counted from the transcript; otherwise the live per-turn counts. */
  tokens_exact: boolean;
  domains: string[];
}

export interface RunNode extends Run {
  children: RunNode[];
  tail: Event[];
}

/** `GET /api/agents`: a run with its item and latest event. */
export interface AgentRow extends Run {
  work: WorkRef | null;
  last: Event | null;
  stop?: Stop | null;
  resumes?: number;
  jobs_open?: number;
  children_live?: number;
  waiting_on_background?: boolean;
  resume_command?: string | null;
  session_name?: string | null;
  /** `Kaze`, or `Kaze/builder-1` for a subagent. */
  name?: string;
}

export interface Stop {
  /** usage_limit, api_error, killed, lost, interrupted, failed or completed. */
  why: string;
  message: string | null;
  resets_at: string | null;
  at: string | null;
}

export type ClaimKind = 'pr' | 'work' | 'branch';

export interface Claim {
  kind: ClaimKind;
  target: string;
  session_id: string;
  how: 'auto' | 'explicit';
  claimed_at: string;
}

export interface Owner extends Claim {
  session_name: string | null;
  session_cwd: string | null;
}

export interface Session {
  id: string;
  cwd: string | null;
  started_at: string;
  last_seen_at: string;
  ended_at: string | null;
  end_reason: string | null;
  is_orchestrator: boolean;
  name?: string | null;
}

export interface SyncHealth {
  attempt_at: string | null;
  ok_at: string | null;
  full_at: string | null;
  error: string | null;
  error_at: string | null;
  warnings: string[];
}

export interface ReviewBy {
  login: string;
  state: PrReview;
  at: string;
}

export interface PrDetail {
  reviews: ReviewBy[];
  requested: string[];
  mergeable: string | null;
  merge_state: string | null;
  updated_at: string | null;
  issues: string[];
  author_login: string | null;
  /** A merged PR's changed paths (first 100) and how many it changes; left out when unknown. */
  files?: string[];
  changed_files?: number;
  /** How many commits the PR has. */
  commits?: number;
}

export interface Check {
  name: string;
  status: string | null;
  conclusion: string | null;
  started_at: string | null;
  completed_at: string | null;
  url?: string | null;
}

export interface GhIssue {
  ref: string;
  url: string;
  repo: string;
  number: number;
  title: string;
  state: 'open' | 'closed';
  author: string | null;
  assignees: string[];
  labels: string[];
  work_id: string | null;
  updated_at: string;
  synced_at: string;
}

export interface Deploy {
  id: string;
  repo: string;
  sha: string;
  workflow: string;
  event: string | null;
  branch: string | null;
  status: string;
  conclusion: string | null;
  url: string | null;
  created_at: string | null;
  updated_at: string | null;
  synced_at: string;
}

export interface IssueLink {
  work_id: string;
  ref: string;
  linked_by: string;
  linked_at: string;
  written: string | null;
}

export interface Lineage {
  issues: { ref: string; url: string | null; issue: GhIssue | null; link: IssueLink | null }[];
  prs: {
    pr: Pr;
    owner: Owner | null;
    deploys: Deploy[];
    tags: { repo: string; sha: string; tags: string[]; checked_at: string } | null;
    prod: { service: string; tag: string | null; in_prod: boolean } | null;
  }[];
  stages: {
    prs_merged: number;
    prs_total: number;
    qa_deployed: boolean;
    qa_verified: boolean;
    done: boolean;
    released_in: string | null;
  };
  owner: Owner | null;
  synced_at: string | null;
  sync_failing: boolean;
}

export interface DecisionRow extends Decision {
  work: WorkRef | null;
  session_name: string | null;
  /** A plan approval an agent answered relaying the owner: it never counts, so it waits for the owner's own Approve and create (LOOM-637). */
  owner_confirms?: boolean;
}

export interface SessionLane {
  session: Session;
  /** live, or quiet (silent past runs.lost_after). */
  status: string;
  runs: AgentRow[];
  claims: Claim[];
  areas: AreaOwner[];
  repos: string[];
  branches: string[];
  unread: number;
  /** What it is on: its item, that item's stage and the latest plain summary. */
  now?: { work: WorkRef; stage: string; summary: string | null } | null;
}

export interface Teammate {
  id: string;
  name: string | null;
  gh_login: string | null;
  prs: Pr[];
  issues: GhIssue[];
  /** LOOM-480: their open Jira issues. */
  jira?: JiraExternal[];
}

export interface UpNextRow {
  work_id: string;
  title: string;
  state: WorkState;
  priority: Priority;
  status: 'fix' | 'queued' | 'resume' | 'ready' | 'waiting' | 'blocked' | 'review';
  why: string;
}

export interface Machine {
  disk_path: string;
  disk_free_bytes: number | null;
  disk_total_bytes: number | null;
  locks: Lock[];
  heavy_dir: { path: string; since: string | null } | null;
  full_access: Grant | null;
  facts: HostFacts;
  /** Whether a heavy run may start now (`[guard]` in loom.toml). */
  health: Verdict;
}

export interface HostFacts {
  free_memory_pct: number | null;
  swap_used_bytes: number | null;
  disk_free_bytes: number | null;
  disk_path: string | null;
  load_1m: number | null;
  cpus: number | null;
}

export interface GuardCheck {
  name: 'memory' | 'swap' | 'disk' | 'load';
  value: number | null;
  limit: number;
  ok: boolean;
  text: string;
}

export interface Verdict {
  ok: boolean;
  checks: GuardCheck[];
  why: string;
}

export type HoldKind = 'topic' | 'migration' | 'port' | 'process';

/** What a session holds besides PRs, items and branches (LOOM-200). */
export interface HoldView {
  id: string;
  kind: HoldKind;
  repo?: string;
  value: string;
  label?: string;
  session_id: string | null;
  run_id?: string;
  work_id?: string;
  branch?: string;
  host?: string;
  held_at: string;
  holder: string | null;
}

export interface OverlapSide {
  branch: string;
  base: string | null;
  pr: string | null;
  pr_label: string | null;
  work_id: string | null;
  session_id: string | null;
  holder: string | null;
}

/** What landing both branches would do, as git tells it: only `merge` and `migration` reach the sessions. */
export type OverlapConflict = 'merge' | 'migration' | 'clean' | 'unchecked';

export interface Overlap {
  repo: string;
  a: OverlapSide;
  b: OverlapSide;
  files: string[];
  conflict?: OverlapConflict;
  migrations?: number[];
}

export interface ProcessView {
  pid: number;
  name: string;
  ports: number[];
  cwd: string | null;
  rss_bytes: number | null;
  hold: string | null;
  session_id: string | null;
  holder: string | null;
  alive: boolean;
  stop_hint: string | null;
}

export interface Waiting {
  run_id: string;
  work_id: string | null;
  session_id: string | null;
  session: string | null;
  since: string;
  position: number;
  eta_secs: number | null;
}

/** `GET /api/coord`: the Coordination page. */
export interface QaSlot {
  domain: string;
  run_id: string | null;
  pid: number;
  host: string;
  command: string | null;
  acquired_at: string;
  lease_until: string;
  pr?: string;
  pr_label: string | null;
  session_id: string | null;
  session_name: string | null;
}

/** A heavy run waiting for disk, memory, swap or load, and why. */
export interface MachineWait {
  pid: number;
  host: string;
  command: string;
  why: string;
  since: string;
  seen_at: string;
  /** Waits for another worktree's run to leave its Cargo target folder, not for the machine: holds back no builder. */
  target_busy?: boolean;
}

export interface Coord {
  at: string;
  overlaps: Overlap[];
  topics: HoldView[];
  reservations: HoldView[];
  processes: ProcessView[];
  queue: Waiting[];
  builders: number;
  /** Null when no owner ceiling is set and no build was measured yet, so nothing limits builders. */
  builders_limit: number | null;
  /** The pool takes no more: a new builder waits in the queue. */
  builders_full: boolean;
  /** Heavy runs waiting for the machine (they hold no slot), each with the measurement that holds it. */
  machine_waits?: MachineWait[];
  typical_builder_secs: number | null;
  /** LOOM-232: who holds the shared QA slot, and for which PR when it is lent. */
  qa: QaSlot | null;
  facts: HostFacts;
  health: Verdict;
  guard: { min_free_memory_pct: number; max_swap_gb: number; min_disk_gb: number; max_load_1m: number; wait: string };
  /** LOOM-480: teammates' open Jira issues on a repo or area of work under way here. */
  external?: ExternalOverlap[];
}

/** LOOM-480: a Jira issue no loom board of ours owns, read back by `loom sync jira`. */
export interface JiraExternal {
  key: string;
  url: string;
  summary: string;
  status: string;
  category: string;
  issue_type: string;
  assignee: string | null;
  person: string | null;
  labels: string[];
  repos: string[];
  board: string | null;
}

export interface ExternalOverlap {
  issue: JiraExternal;
  items: string[];
  shared: string[];
}

/** LOOM-311: a session loom can't reach, with the cause and the fix. */
export interface Unreachable {
  session_id: string;
  name: string;
  cause: 'usage_limit' | 'api_error' | 'no_wake_module' | 'wake_module_stopped' | 'silent' | string;
  since: string;
  why: string;
  fix: string;
  resets_at?: string;
}
/** LOOM-311: a request sent again and escalated that its recipient still hasn't answered. */
export interface NotAnswering {
  session_id: string;
  name: string;
  request: string;
  from: string;
  since: string;
  why: string;
}
export interface Reach {
  unreachable: Unreachable[];
  not_answering: NotAnswering[];
}

export interface Home {
  at: string;
  seq: number;
  needs_me: { decisions: DecisionRow[]; waiting_on_review: number; reviews: Pr[]; conflicts?: Conflict[]; messages?: Message[]; system?: Message[]; count: number };
  live: { attention: AgentRow[]; sessions: SessionLane[]; teammates: Teammate[]; leases: Lease[] };
  up_next: { items: UpNextRow[]; free_slots: number; held_by: string | null };
  sync: SyncHealth;
  /** The sync's last success is so old that PR data may be stale (`loom serve` stuck or not running). */
  sync_stalled?: string;
  reach?: Reach;
  machine: Machine;
  /** `loom serve --demo`: demo data, not the owner's board. */
  demo?: boolean;
  /** The board build the server serves (its entry script); another one than this tab's means loom was updated. */
  build?: string;
  /** LOOM-645: "33 items quiet 3+ days · 2 corrected today", from the last truth check. */
  truth?: string;
  /** When the truth check last ran. */
  truth_at?: string;
  /** What shipped since the owner's previous look at Home. */
  shipped?: { work: WorkRef; at: string; unverified: boolean }[];
  /** Each approved plan not done: status by rule, why, and its dates. */
  /** Open epics on now as progress rows, at risk first. */
  epics?: EpicRow[];
  /** LOOM-503: who carries what, per person and per live session. */
  load?: TeamLoad;
}

/** LOOM-491: a plan's management report (GET reads it; POST records it as sent). */
export interface PlanReport {
  work_id: string;
  status: string;
  why: string;
  likely: string | null;
  latest: string | null;
  markdown: string;
  html: string;
}

/** One person's or session's load (`ops::load`). */
export interface Load {
  /** The person's or session's id, for the board's filter. */
  id: string;
  name: string;
  holder: 'person' | 'session';
  open: string[];
  critical: string[];
  reviews: number;
  shipped_week: string[];
  over: boolean;
  /** Open items on now it is accountable for; never counted as load. */
  accountable?: number;
  tickets?: string[];
}

export interface TeamLoad {
  people: Load[];
  sessions: Load[];
  max_items: number;
}

/** LOOM-503: one open epic as one progress row (`GET /api/epics`, Home's `epics`): the same view everywhere. */
export interface EpicRow {
  work: WorkRef;
  horizon: Horizon;
  /** The likely date misses the plan's deadline. */
  late?: boolean;
  /** Who an open decision on it waits on. */
  waiting_on?: string;
  /** The title cut to fit one line. */
  title: string;
  parts: Parts;
  status: 'at_risk' | 'waiting' | 'on_track' | 'done_this_week' | 'done' | 'not_started';
  /** Why it is at risk, in plain words. */
  reasons: string[];
  /** "live for customers likely Mon 7 Dec (latest Wed 9 Dec)", "no date yet: Ana owes the plan", "live". */
  when: string;
  likely_in?: number;
}

export interface Decision {
  id: string;
  kind: DecisionKind;
  what: string;
  ask: string;
  unblocks: string;
  options: string[];
  gate_for: GateFor | null;
  work_id: string | null;
  run_id: string | null;
  asked_by_session: string | null;
  asked_by: string;
  opened_at: string;
  state: DecisionState;
  answer: string | null;
  answered_by: string | null;
  /** Set when an agent answered under full access, on the owner's behalf. */
  answered_grant?: string;
  answered_at: string | null;
  closed_at: string | null;
  /** Gates the sync opened: they reach the owner once ready (green checks and a review on the PR's head). */
  /** Replayed history of a merge gate from before merges stopped asking; nothing reads it. */
  stage?: string;
  reviewed_head?: string;
  /** Where the standing answer came from. */
  answer_from?: AnswerFrom;
}

export type AnswerVia = 'board' | 'terminal' | 'prompt' | 'session' | 'council' | 'import';

/** An answer's provenance: the owner on the board or in a terminal, an agent in a session, or the council. */
export interface AnswerFrom {
  via: AnswerVia;
  actor: string;
  session_id?: string;
  handle?: string;
  relayed?: boolean;
  context?: string;
  head?: string;
  replaced?: string;
  reason?: string;
}

/** Two places that disagree about one question (`ops::decide::conflicts`). */
export interface Conflict {
  kind: 'later_answer' | 'same_question';
  decision: string;
  other?: string;
  what: string;
  work_id?: string;
  standing: string;
  standing_from?: AnswerFrom;
  other_answer: string;
  other_from?: AnswerFrom;
  at: string;
}

export interface AnswerStep {
  answer: string;
  by: string;
  at: string;
  from: AnswerFrom;
  kind: 'answered' | 'superseded' | 'conflict';
}

export type ProofMark = 'yes' | 'no' | 'na';
export type ProofKey = 'review' | 'ci' | 'qa_deploy' | 'qa_verified' | 'deploy_audit' | 'rollout';

export interface ProofLink {
  label: string;
  url: string;
}

export interface ProofCell {
  key: ProofKey;
  label: string;
  mark: ProofMark;
  text: string;
  links?: ProofLink[];
}

export interface ProofDep {
  label: string;
  url: string;
  service: string | null;
  in_prod: boolean;
  state: string;
}

export type CouncilKind = 'review_on_head' | 'ci_on_head' | 'evidence_flag' | 'migration_unique' | 'deploy_audit' | 'owner';

export interface CouncilCheck {
  id: string;
  name: string;
  kind: CouncilKind;
  mark: 'pass' | 'fail' | 'owner';
  why: string;
  link?: string;
}

export interface CouncilVerdict {
  pr: string;
  label: string;
  head: string | null;
  when: 'merge' | 'release';
  checks: CouncilCheck[];
  passed: boolean;
  needs_owner: boolean;
}

/** The proof matrix (`ops::proof`): each cell computed from facts, with links. */
export interface ProofMatrix {
  work_id: string;
  cells: ProofCell[];
  deps: ProofDep[];
  council: CouncilVerdict[];
  ready: boolean;
}

export type TrainState = 'ready' | 'ready_after' | 'blocked' | 'empty';

export interface TrainPr {
  url: string;
  label: string;
  title: string | null;
  base: string | null;
  merged_at: string | null;
  author: string | null;
}

export interface TrainItem {
  id: string;
  title: string;
  stage: Stage;
  prs: TrainPr[];
  matrix: ProofMatrix;
  next: NextStep;
}

/** The one next step on an item and who owns it (`ops::next_step`). */
export interface NextStep {
  what: string;
  owes: 'owner' | 'agent' | 'waits' | 'nobody';
  who?: string;
  command?: string;
}

export interface ServiceTrain {
  key: string;
  repo: string | null;
  tag: string | null;
  tagged_at: string | null;
  items: TrainItem[];
  untracked: TrainPr[];
  after: string[];
  state: TrainState;
  reasons: string[];
  rollback: TrainRollback;
}

/** LOOM-224: the steps back to the tag in prod, and the items a plain revert can't undo. */
export interface TrainRollback {
  to: string | null;
  steps: string[];
  notes: { work_id: string; pr: string; noted: boolean }[];
}

/** `GET /api/train`: per service what merged since its prod tag, the tag order, ready or not. */
export interface Train {
  at: string;
  order: string[];
  cycle: string[];
  services: ServiceTrain[];
}

/** Full access for agents (`loom grant`). */
export interface Grant {
  id: string;
  granted_by: string;
  granted_at: string;
  until: string | null;
  revoked_by: string | null;
  revoked_at: string | null;
  active: boolean;
}

export interface Evidence {
  id: string;
  work_id: string;
  run_id: string | null;
  proof_n: number | null;
  kind: string;
  revision: string | null;
  ref: string | null;
  body_md: string;
  ok: boolean;
  created_by: string;
  created_at: string;
  flags?: string[];
}

export interface Pr {
  url: string;
  repo: string;
  number: number;
  author_id: string | null;
  branch: string | null;
  /** The branch it merges into; null for rows synced before loom read it. */
  base: string | null;
  work_id: string | null;
  /** The other items it delivers. */
  also_work?: string[];
  title: string | null;
  state: PrState;
  review: PrReview;
  awaiting: 'none' | 'owner' | 'team' | 'stale';
  review_rounds: number;
  ci: CiState;
  checks: unknown;
  head_sha: string | null;
  merge_sha: string | null;
  opened_at: string | null;
  merged_at: string | null;
  synced_at: string;
  detail?: PrDetail;
}

export interface Comment {
  id: string;
  work_id: string;
  actor_id: string;
  body_md: string;
  created_at: string;
}

export interface WorkRef {
  id: string;
  title: string;
  state: WorkState;
  stage?: Stage;
}

export interface Proof {
  n: number;
  text: string;
  evidence_id: string | null;
}

export interface WorkView {
  work: Work;
  blocked_by: WorkRef[];
  blocks: WorkRef[];
  children: WorkRef[];
  domains: string[];
  proofs: Proof[];
  runs: RunNode[];
  evidence: Evidence[];
  decisions: Decision[];
  prs: Pr[];
  comments: Comment[];
  events: Event[];
  handoff?: Handoff | null;
  html: { body: string; comments: Record<string, string>; evidence: Record<string, string>; handoff?: string; thread?: Record<string, string> };
  lineage?: Lineage | null;
  thread?: ThreadEntry[];
  /** Its children's progress (`GET /api/work/:id`); null for an item with none. */
  progress?: Progress | null;
  /** LOOM-493: commits, files, areas, overlaps, mistakes, room, Jira card and freshness. */
  facts?: ItemFacts | null;
  /** The proof matrix, from facts. */
  matrix?: ProofMatrix;
  /** Where it stands: stage, paused, children shipped. */
  standing?: { stage: Stage; paused?: boolean; unverified?: boolean; parts?: Parts; waits?: string[]; failing?: string[] };
  /** The next step and who owns it. */
  next?: NextStep;
  /** PRs naming the item whose author isn't on it: proposed, not linked (LOOM-275). */
  proposed_prs?: ProposedLink[];
}

export interface ProposedLink {
  url: string;
  work_id: string;
  repo: string;
  number: number;
  author?: string;
  branch?: string;
  at: string;
}

export interface Limit {
  name: string;
  load: number;
  limit: number | null;
  mode: 'refuse' | 'wait' | 'warn' | 'show';
  status: LimitStatus;
  detail: string | null;
}

export interface Lock {
  domain: string;
  run_id: string | null;
  pid: number;
  child_pid: number | null;
  host: string;
  command: string | null;
  acquired_at: string;
  lease_until: string;
}

export interface DomainLoad {
  name: string;
  mode: 'advisory' | 'serialize' | 'exclusive';
  runs: string[];
  lock: Lock | null;
  conflict: boolean;
}

export interface Capacity {
  at: string;
  limits: Limit[];
  domains: DomainLoad[];
  queued: { run_id: string; work_id: string | null; kind: RunKind; since: string }[];
  line: string;
}

export interface Board {
  seq: number;
  columns: { state: WorkState; cards: WorkCard[] }[];
  team_prs: Pr[];
  /** When the GitHub sync last wrote a PR; null if it never ran. */
  gh_synced_at: string | null;
  needs_you: Decision[];
  waiting_on_review: number;
  capacity: Capacity;
  sync?: SyncHealth;
}

export interface WorkCreate {
  title: string;
  body_md: string;
  type: WorkType;
  repo: string | null;
  areas: string[];
  priority: Priority;
  risk: Risk;
  parent_id: string | null;
  accountable_id: string | null;
  state: 'backlog' | 'todo';
  horizon?: Horizon;
  blocked_by: string[];
  domains: string[];
  proofs: string[];
  ext_source?: 'linear' | 'github' | null;
  ext_ref?: string | null;
}

/** Absent or `null` keys stay as they are, except that `null` clears repo, parent_id and accountable_id. */
export type WorkEdit = Partial<{
  title: string | null;
  body_md: string | null;
  type: WorkType | null;
  repo: string | null;
  areas: string[] | null;
  priority: Priority | null;
  risk: Risk | null;
  parent_id: string | null;
  accountable_id: string | null;
  blocked_by: string[] | null;
  domains: string[] | null;
  add_proofs: string[];
}>;

export interface WorkCreated {
  work: Work;
  similar: { id: string; title: string; state: WorkState; score: number }[];
}

export interface ApiErrorBody {
  error: { code: string; exit: number; message: string; details?: unknown };
}

/** `GET /api/runs/:id`. */
export interface RunView {
  run: Run;
  work: WorkRef | null;
  parent: Run | null;
  children: Run[];
  events: Event[];
  /** Each shown run's name: `Kaze`, `Kaze/builder-1`. */
  names?: Record<string, string>;
}

/** `GET /api/decisions/:id`. */
export interface DecisionView {
  decision: Decision;
  work: WorkRef | null;
  events: Event[];
  answers?: AnswerStep[];
  conflicts?: Conflict[];
  /** A plan approval an agent answered relaying the owner: it waits for the owner's own Approve and create. */
  owner_confirms?: boolean;
}

export interface ReleaseRow {
  id: string;
  tags: Record<string, string>;
  recorded_at: string;
  verified_at: string | null;
  work_ids: string[];
  work: WorkRef[];
  /** LOOM-224: per service, the tag this release replaced and the steps back to it. */
  rollback?: Record<string, { prev: string; steps: string[] }>;
  /** LOOM-506: the sync recorded it from its tag's passing prod deploy. */
  detected: boolean;
  /** It passed its prod checks, or a later checked release of its services covers it. */
  checked: boolean;
  /** Not checked 12h after it was recorded. */
  checks_missing: boolean;
}

/** A release key: its tag in prod (null if never released), the tag before, and the PRs merged since, by
 * the branch they merged into (`release`, `patch-release`, `main`; `unknown` before bases were synced). */
export interface ServiceStatus {
  key: string;
  repo: string | null;
  tag: string | null;
  release_id: string | null;
  recorded_at: string | null;
  verified_at: string | null;
  before: string | null;
  merged_since: Record<string, Pr[]>;
  /** A repo that ships by install: its latest recorded install. */
  installed?: { sha: string; at: string };
}

/** `GET /api/releases`; `at` is the server's now. */
export interface ReleasesView {
  at: string;
  synced_at: string | null;
  services: ServiceStatus[];
  releases: ReleaseRow[];
  leases: Lease[];
}

// Item thread, comments, directory, saved views, insights and the agent packet (loom CONTRACT.md).
export type MirrorState = 'pending' | 'posted' | 'failed';
export interface CommentMirror {
  state: MirrorState;
  target: string;
  url?: string;
  error?: string;
}
/** `Comment` as the comment routes return it: edits and the GitHub mirror ride along when set. */
export interface LoomComment extends Comment {
  edited_at?: string;
  deleted_at?: string;
  mirror?: CommentMirror;
}
export type ThreadSource = 'loom' | 'issue' | 'pr' | 'ci' | 'agent' | 'release';
export type ThreadKind =
  | 'comment'
  | 'issue_body'
  | 'issue_comment'
  | 'pr_body'
  | 'pr_comment'
  | 'review'
  | 'review_comment'
  | 'commit'
  | 'pr_opened'
  | 'pr_ready'
  | 'pr_merged'
  | 'pr_closed'
  | 'check_failed'
  | 'deploy'
  | 'tag'
  | 'release'
  | 'run_started'
  | 'run_ended'
  | 'run_error'
  | 'run_lost'
  | 'evidence'
  | 'decision_asked'
  | 'decision_answered'
  | 'gate_reviewed'
  | 'gate_staged'
  | 'created'
  | 'moved'
  | 'blocked'
  | 'unblocked'
  | 'cancelled'
  | 'issue_linked';
export interface ThreadEntry {
  id: string;
  at: string;
  source: ThreadSource;
  kind: ThreadKind;
  actor: string | null;
  actor_kind: 'human' | 'agent' | 'service' | 'github';
  title: string;
  body_md?: string;
  url?: string;
  ref?: string;
  path?: string;
  line?: number;
  state?: string;
  comment_id?: string;
  edited_at?: string;
  mirror?: CommentMirror;
  run_id?: string;
  decision_id?: string;
}
/** `GET /api/work/:id` adds these to `WorkView`. */
export interface WorkThread {
  thread: ThreadEntry[];
  html: { thread: Record<string, string> };
}
export interface CommentPost {
  body_md: string;
  mirror?: boolean;
}
export interface DirectoryPerson {
  id: string;
  kind: 'human' | 'agent' | 'service';
  name: string | null;
  gh_login: string | null;
  linear_id: string | null;
  is_self: boolean;
}
export interface Directory {
  self: string;
  people: DirectoryPerson[];
  sessions: Session[];
}
export interface SavedView {
  id: string;
  name: string;
  filters: Record<string, string>;
  group: string;
  layout: 'board' | 'list';
}
export interface InsightStat {
  median_s: number | null;
  p90_s: number | null;
  n: number;
}
export interface InsightWeek {
  start: string;
  done: number;
  released: number;
  merged_prs: number;
  runs: number;
  runs_failed: number;
}
/** As the API reports them: uncached input, output, cache reads, cache writes. */
export interface InsightTokens {
  tokens_in: number;
  tokens_out: number;
  cache_read: number;
  cache_write: number;
}
export interface Insights {
  at: string;
  window: string;
  weeks: (InsightWeek & InsightTokens)[];
  lead: {
    idea_to_merged: InsightStat;
    idea_to_done: InsightStat;
    idea_to_prod: InsightStat;
    review_wait: InsightStat;
    qa_to_prod: InsightStat;
  };
  agents: { outcomes: { outcome: string; n: number }[]; failures: { reason: string; n: number }[] };
  models: ({ model: string; runs: number } & InsightTokens)[];
  items: ({ work_id: string; title: string; runs: number } & InsightTokens)[];
  releases: { id: string; recorded_at: string; tags: Record<string, string>; work: number }[];
  /** Time loom held work back, by cause, in all and per day (`loom.blocked`). */
  blocked?: InsightBlockedTime & { days: ({ day: string } & InsightBlockedTime)[] };
}
export interface InsightBlockedTime {
  gate_s: number;
  queue_s: number;
  busy_s: number;
  turned_away?: number;
}
export interface Brief {
  id: string;
  title: string;
  state: WorkState;
  exec: ExecState | null;
  priority: Priority;
  repo: string | null;
  outcome: string;
  proofs: { n: number; text: string; met: boolean }[];
  blockers: string[];
  decisions: { id: string; what: string; gate: GateFor | null }[];
  prs: { url: string; state: PrState; ci: CiState; review: PrReview }[];
  recent: string[];
  next: string;
  next_step: NextStep;
  standing?: { stage: Stage; paused?: boolean; unverified?: boolean; parts?: Parts };
  handoff?: string;
  lessons?: string[];
}

// Planning and the cross-session record (CONTRACT.md: Planned, handoffs, messages, areas, release leases).

/** The pinned handoff note on an item: its latest version. */
export interface Handoff {
  work_id: string;
  body_md: string;
  updated_at: string;
  updated_by: string;
  version: number;
}

/** `GET /api/planned`. */
export interface Planned {
  at: string;
  now_off_board: WorkCard[];
  next: WorkCard[];
  later: WorkCard[];
  issues: GhIssue[];
  /** Untriaged issues untouched on GitHub for 60 days. */
  stale_issues?: string[];
  /** Builder slots free now, and how each next or later item fits them. */
  free_slots?: number;
  fits?: Record<string, PlanFit>;
  issues_synced_at: string | null;
}

/** LOOM-503: an epic's parts (its children and its own work once it has a PR), the one progress measure every
 *  surface shows: live in prod, tested and waiting to go live, being built, of all. */
export interface Parts {
  live: number;
  tested: number;
  started: number;
  total: number;
  /** The share of parts live, rounded down: the one progress percent. */
  pct: number;
  /** "38% · 8 of 21 parts live". */
  words: string;
  /** "Partly live: 3 of 8 parts", "Tested, waiting to go live", "Live: all 8 parts". */
  headline: string;
}

/** An epic's counts over its direct children, all from recorded facts. */
export interface Progress {
  /** Cancelled children left out. */
  children: number;
  /** Every child by state, cancelled included. */
  by_state: Partial<Record<WorkState, number>>;
  /** Every child by stage, cancelled included. */
  by_stage: Partial<Record<Stage, number>>;
  /** The epic's stage rolled up from its own work and its children. */
  stage: Stage;
  released: number;
  /** How much is live. */
  parts?: Parts;
  /** Over the children and the epic. */
  proofs_met: number;
  proofs_total: number;
  prs_merged: number;
  prs_open: number;
  /** Children not on now that haven't started. */
  proposed: number;
  stuck: number;
  moved_at: string | null;
}
export interface PlanItem {
  key: string;
  id: string;
  title: string;
  repo: string | null;
  type: WorkType;
  risk: Risk;
  priority: Priority;
  accountable_id: string | null;
  blocked_by: string[];
  domains: string[];
  proofs: string[];
}
export interface Decomposition {
  parent_id: string;
  applied: boolean;
  approved_by: string | null;
  items: PlanItem[];
}
/** A plan an agent proposed (`work decompose --propose`), waiting on the owner. */
export interface Proposal {
  decision_id: string;
  asked_by: string;
  opened_at: string;
  items: PlanItem[];
}
export interface Epic {
  card: WorkCard;
  progress: Progress;
  /** Empty on the overview. */
  children: WorkCard[];
  proposal: Proposal | null;
}
export interface Roadmap {
  at: string;
  seq: number;
  seen_seq: number;
  epics: Epic[];
  /** Plan changes by anyone but the owner since `seen_seq`, newest first. */
  changes: Event[];
}
export interface ShipPr {
  pr: Pr;
  work: WorkRef | null;
}
export interface Ships {
  services: { key: string; tag: string | null; merged: ShipPr[] }[];
  done_unreleased: WorkRef[];
  ready_to_merge: ShipPr[];
}
export interface Overview {
  at: string;
  seq: number;
  /** The last 7 days of starts, reviews, done, merges, releases, new and cancelled items, newest first. */
  moved: Event[];
  /** The week's totals over every record. */
  counts: MetricCounts;
  works: Record<string, WorkRef>;
  ships: Ships;
  epics: Epic[];
}

export interface AreaClaim {
  repo: string;
  glob?: string;
  session_id: string;
  claimed_at: string;
}

export interface AreaOwner extends AreaClaim {
  session_name: string | null;
  live: boolean;
  lapses_at: string;
}

/** A release lease held now (`loom lock run release:<service>`). */
export interface Lease extends Lock {
  service: string;
  session_id: string | null;
  session_name: string | null;
}

export type MessageKind = 'fyi' | 'request' | 'reply' | 'handoff' | 'ack';

export interface Message {
  id: string;
  at: string;
  direction: 'in' | 'out';
  kind: MessageKind;
  from_actor: string;
  from_session: string | null;
  from_name: string | null;
  from_agent?: string;
  to: string;
  to_agent?: string;
  text: string;
  reply_to?: string;
  work?: string;
  by?: string;
  detail?: Record<string, unknown>;
  recipients?: string[];
  seq?: number;
  acked_at?: string;
  /** Files sent with it (LOOM-316), each with the local path the receiving session reads. */
  files?: MsgFile[];
  /** `board` when the owner wrote it on the board. */
  via?: string;
  /** The desk thread it is in: a session id, or `all`. */
  desk?: string;
}

export interface MsgFile {
  id: string;
  name: string;
  mime: string;
  bytes: number;
  path: string;
}

/** A thread on the owner's desk (`GET /api/room/desk`). */
export interface DeskThread {
  id: string;
  desk: string;
  label: string;
  live: boolean;
  /** Ended, or quiet as long as `room who` calls a session gone: folded away on the desk. */
  gone: boolean;
  messages: number;
  unread: number;
  open: number;
  last_at?: string;
  last?: string;
  last_from_owner: boolean;
  work?: string;
}

/** One page of a desk thread (`GET /api/room/desk/:id`). */
export interface DeskPage {
  id: string;
  desk: string;
  label: string;
  live: boolean;
  messages: Message[];
  before?: number;
  refs: Record<string, RoomRef>;
  read_upto: number;
}

/** What an upload kept (`POST /api/room/uploads`). */
export interface Uploaded {
  name: string;
  sha256: string;
  ext: string;
  mime: string;
  bytes: number;
  withheld: number;
}

export interface StatusPr {
  label: string;
  url: string;
  state: 'draft' | 'open' | 'merged' | 'closed';
  ci: 'none' | 'pending' | 'success' | 'failure';
}

/** One item's status card (`GET /api/room/status/:id`). */
export interface ItemStatus {
  id: string;
  title: string;
  stage: Stage;
  repo?: string;
  prs: StatusPr[];
  cells: ProofCell[];
  prod?: string;
  working: string[];
  blocked: boolean;
  changes: FeedLine[];
  changed: number;
  seen_upto: number;
}

export interface TaskCheck {
  passed: boolean;
  note: string;
  by: string;
  at: string;
}

/** A decision answered or closed lately, with its live state. */
export interface Settled {
  id: string;
  kind: DecisionKind;
  what: string;
  state: DecisionState;
  answer?: string;
  work_id?: string;
  at: string;
  check?: TaskCheck;
}

/** The owner's view of the room (`GET /api/room/owner`). */
export interface OwnerRoom {
  now: Now;
  settled: Settled[];
  desk: DeskThread[];
  seen_upto: number;
}

/** A room channel (`GET /api/room/channels`, `loom room channels --json`). */
export interface Channel {
  id: string;
  label: string;
  kind: 'all' | 'owner' | 'repo' | 'item';
  stage?: Stage;
  messages: number;
  unread: number;
  /** LOOM-580: unread messages that name the owner or are addressed to them. */
  mentions: number;
  open: number;
  last_at?: string;
}

/** A top-level message in a channel, its thread folded to a count. */
export interface StreamPost extends Message {
  replies: number;
  last_reply_at?: string;
  repliers?: string[];
  open: boolean;
  /** The sender in plain words ("Kaze builder"). */
  who: string;
  /** The post names the owner, by the rule the channel's mention count uses (LOOM-580). */
  for_owner?: boolean;
}

/** An item, decision, PR or file a message mentions, as one line. */
export interface RoomRef {
  id: string;
  kind: 'work' | 'decision' | 'pr' | 'artefact';
  title: string;
  state?: string;
  proofs?: string;
  image?: string;
}

/** One page of a channel (`GET /api/room/stream`). */
export interface StreamPage {
  channel: string;
  posts: StreamPost[];
  before?: number;
  waiting: StreamPost[];
  refs: Record<string, RoomRef>;
  read_upto: number;
  /** loom's own notices left out of this page (quiet by default). */
  notices_hidden: number;
}

export interface Receipt {
  to: string;
  delivered_at: string;
  seen_at?: string;
}

/** One message with its replies and receipts (`GET /api/room/messages/:id`). */
export interface MessageView {
  message: Message;
  receipts: Receipt[];
  replies: Message[];
}

/** One member of the room (`GET /api/room`, `loom room who --json`). */
export interface RoomMember {
  handle: string;
  session_id: string;
  agent_id?: string;
  parent?: string;
  run_id?: string;
  kind: string;
  status: string;
  since?: string;
  last_seen_at: string;
  is_orchestrator: boolean;
  work: string[];
  doing?: string;
  running?: { command: string; since: string };
  waiting_on: string[];
  owes: string[];
  unread: number;
  claims: number;
  /** What it is doing in plain words, and since when. */
  action?: string;
  action_at?: string;
  /** The agent runtime it runs under (`claude`, `codex`). */
  runtime?: string;
  /** Its desk on the room map. */
  desk?: { x: number; z: number; pinned: boolean };
  /** Its room mates, the one it hears first first. */
  near?: string[];
}

export interface Supervisor {
  session_id: string;
  handle: string;
  since: string;
  until?: string;
  by: string;
  why?: string;
}

export interface Room {
  me: string | null;
  members: RoomMember[];
  supervisor?: Supervisor;
  messages?: Message[];
}

export type PinKind = 'rule' | 'credentials' | 'release_owner' | 'frozen_branch' | 'note';

export interface Pin {
  id: string;
  kind: PinKind;
  text: string;
  work?: string;
  by: string;
  by_handle?: string;
  at: string;
}

export interface Artefact {
  id: string;
  name: string;
  sha256: string;
  ext: string;
  mime: string;
  bytes: number;
  withheld: number;
  work?: string;
  msg?: string;
  /** The owner task it is attached to. */
  decision?: string;
  note?: string;
  by: string;
  by_handle?: string;
  at: string;
}

/** An owner task's attachment: text files rendered (`html`) and as plain text for Copy; images neither. */
export interface TaskFile extends Artefact {
  html?: string;
  text?: string;
}

/** `POST /api/render`: one text as sanitised HTML, and its preview when it is longer than the cut asked for. */
export interface RenderedText {
  html: string;
  preview?: string;
}

/** `GET /api/decisions/:id/task`: the body rendered and as the plain text Copy puts on the clipboard. */
export interface TaskView {
  id: string;
  html: string;
  text: string;
  files: TaskFile[];
}

export interface ThreadSummary {
  work: string;
  title: string;
  messages: number;
  open_requests: number;
  last_at: string;
  last_from: string;
  last_text: string;
}

export interface RoomThread {
  work: string;
  title: string;
  messages: Message[];
  pins: Pin[];
  artefacts: Artefact[];
  /** Who a message posted to the item (`work:<ID>`) reaches now. */
  reaches?: Reach;
}

/** The live sessions a message to an item reaches; none means it waits for the next one. */
export interface Reach {
  to: string;
  members: { session: string; handle: string; why: string[] }[];
  /** Messages already waiting for the next session that takes the item. */
  waiting: number;
}

export interface RoomFound {
  query: string;
  messages: Message[];
  pins: Pin[];
  artefacts: Artefact[];
}

export interface RoomDigest {
  since: string;
  messages: number;
  by_member: [string, number][];
  threads: ThreadSummary[];
  unanswered: string[];
  pins: Pin[];
  artefacts: Artefact[];
  decisions_asked: number;
  decisions_answered: number;
  supervisor?: Supervisor;
}

export interface Sent {
  id: string;
  to: string;
  recipients: string[];
  note?: string;
}

/** `GET /api/sessions/:id`. */
export interface SessionView {
  session: Session;
  lane: SessionLane | null;
  areas: AreaOwner[];
  claims: Claim[];
  repos: string[];
  messages: Message[];
}

// The mistake history (LOOM-152): `GET /api/mistakes`.
export type MistakeKind =
  | 'tool_error'
  | 'wrong_tool'
  | 'hallucination'
  | 'wrong_direction'
  | 'instruction_conflict'
  | 'context_overload'
  | 'process_skip'
  | 'code_defect'
  | 'flaky_test'
  | 'other';
export const MISTAKE_KINDS: MistakeKind[] = [
  'tool_error',
  'wrong_tool',
  'hallucination',
  'wrong_direction',
  'instruction_conflict',
  'context_overload',
  'process_skip',
  'code_defect',
  'flaky_test',
  'other',
];
/** LOOM-201: from the facts. `prevented` records are guard hits, shown per guard. */
export type Outcome = 'prevented' | 'caught_before_merge' | 'escaped';
export type Provenance = 'observed' | 'human' | 'agent_claim';
export type DetectedBy = 'owner' | 'reviewer' | 'ci' | 'hook' | 'self';
export const DETECTED_BY: DetectedBy[] = ['owner', 'reviewer', 'ci', 'hook', 'self'];
export const MISTAKE_SOURCES = ['skill', 'agents_md', 'claude_md', 'memory', 'rules', 'hook'] as const;

export interface MistakeNote {
  n: number;
  provenance: Provenance;
  actor_id: string;
  at: string;
  text: string;
}

export interface Mistake {
  id: string;
  kind: MistakeKind;
  provenance: Provenance;
  signal?: string;
  at: string;
  recorded_at: string;
  recorded_by: string;
  session_id: string | null;
  run_id: string | null;
  agent_id: string | null;
  work_id: string | null;
  repo: string | null;
  cwd: string | null;
  git_head: string | null;
  git_branch: string | null;
  tool: string | null;
  tool_input: string | null;
  exit_code: number | null;
  is_error: boolean | null;
  error_text: string | null;
  loaded: string[];
  context_tokens: number | null;
  transcript_path: string | null;
  transcript_ref: string | null;
  detected_by: DetectedBy | null;
  fix_ref: string | null;
  impact_ref: string | null;
  outcome: Outcome;
  class_id: string | null;
  caused_by: string | null;
  files: string[];
  leak: boolean;
  /** The `[[layer]]` that caught it, from its facts; null for guard hits and records no layer describes. */
  caught_at: string | null;
  should_catch_at: string | null;
  notes: MistakeNote[];
}

export interface MistakeCount {
  key: string;
  n: number;
}

export interface MistakeStats {
  escaped: number;
  caught_before_merge: number;
  prevented: number;
  guards: Guard[];
  total: number;
  claims_left_out: number;
  by_kind: MistakeCount[];
  by_repo: MistakeCount[];
  by_tool: MistakeCount[];
  by_signal: MistakeCount[];
  by_detected_by: MistakeCount[];
  by_source: MistakeCount[];
  by_loaded: MistakeCount[];
  by_context: MistakeCount[];
}

export interface Mistakes {
  mistakes: Mistake[];
  stats: MistakeStats;
}

// What loom learns from its data (LOOM-201): `GET /api/learning`.
export type EnforceLevel = 'architecture' | 'type' | 'lint' | 'test' | 'hook' | 'skill' | 'doc' | 'none';
export interface Guard {
  key: string;
  signal: string;
  hits: number;
  recent: number;
  last_at: string;
  example: string;
  class_id?: string;
  lever?: string;
  missing_lever: boolean;
}
export interface ClassRow {
  id: string;
  title: string;
  kind: MistakeKind;
  repo: string | null;
  scope: string | null;
  rule: string | null;
  level: EnforceLevel;
  min_level: EnforceLevel;
  enforcement_ref: string | null;
  proven_by: string | null;
  enforced_at: string | null;
  status: 'open' | 'enforced' | 'retired';
  work_id: string | null;
  created_by: string;
  created_at: string;
  updated_at: string;
  count: number;
  escaped: number;
  caught: number;
  prevented: number;
  leaks: string[];
  last_seen: string | null;
}
export interface FlakeHit {
  run_ref: string;
  sha: string | null;
  at: string;
  provenance: Provenance;
  recorded_by: string;
}
export interface Flake {
  id: string;
  repo: string;
  test: string;
  status: 'open' | 'quarantined' | 'fixed';
  quarantine_ref: string | null;
  fix_ref: string | null;
  work_id: string | null;
  created_at: string;
  hits: FlakeHit[];
}
export interface AreaStat {
  repo: string;
  area: string;
  escaped: number;
  caught: number;
  open_classes: string[];
  leaks: number;
  flakes: number;
  line: string;
}
export interface LayerRow {
  id: string;
  name: string;
  caught: number[];
  total: number;
  leaks: string[];
  /** Nothing was ever placed at this layer: its results are missing, not a clean zero. */
  missing: boolean;
}
export interface Learning {
  weeks: { start: string; escaped: number; caught: number }[];
  layers: LayerRow[];
  classes: ClassRow[];
  guards: Guard[];
  flakes: Flake[];
  reviews: {
    findings: number;
    by_severity: MistakeCount[];
    by_outcome: MistakeCount[];
    downgraded: number;
    by_reviewer: { reviewer: string; blockers: number; unproven: number; false_blocker_rate: number | null }[];
    missed: { mistake_id: string; pr_url: string; head: string | null; review: string | null }[];
    escaped_with_pr: number;
  };
  areas: AreaStat[];
}

/** `/api/feed` (loom/src/domain/ops/feed.rs): a page of lines, newest first; `next` is the older page's cursor. */
export type FeedKind = 'push' | 'pr' | 'ci' | 'deploy' | 'release' | 'stage' | 'evidence' | 'decision' | 'room';
export const FEED_KINDS: FeedKind[] = ['push', 'pr', 'ci', 'deploy', 'release', 'stage', 'evidence', 'decision', 'room'];
export interface FeedPr {
  url: string;
  number: number;
  title: string | null;
  state: PrState;
}
export interface FeedLine {
  id: string;
  at: string;
  /** The event that made the line. */
  seq: number;
  upd_seq: number;
  kind: FeedKind;
  verb: string;
  text: string;
  outcome: string | null;
  repo: string | null;
  branch: string | null;
  pr: FeedPr | null;
  works: WorkRef[];
  person: string | null;
  who: string;
  session_id: string | null;
  run_id: string | null;
  url: string | null;
}
export interface Named {
  id: string;
  name: string;
}
export interface Feed {
  at: string;
  seq: number;
  rows: FeedLine[];
  next: string | null;
  /** What the filters offer: repo keys, people, the sessions of the last week. */
  filters: { repos: string[]; people: Named[]; sessions: Named[] };
}

/** `/api/progress` (loom/src/domain/ops/progress.rs): the team's weekly flow. */
export interface ProgressWeek {
  start: string;
  merged: number;
  verified: number;
  shipped: number;
  started: number;
  releases: number;
  commits: number;
}
export interface StageFlow {
  stage: Stage;
  median_h: number | null;
  p90_h: number | null;
  n: number;
  by_week: (number | null)[];
  waiting: number;
  oldest_h: number | null;
  oldest: string | null;
}
export interface EpicFlow {
  id: string;
  title: string;
  stage: Stage;
  /** How much is live: the one progress number. */
  parts?: Parts;
  shipped: number[];
  merged: number[];
}
export interface PersonFlow {
  id: string;
  name: string;
  self: boolean;
  merged: number[];
  opened: number[];
  commits: number[];
}
export interface SessionFlow {
  id: string;
  name: string;
  commits: number;
  prs: number;
  items: number;
  last_at: string;
}
export interface FlowProgress {
  at: string;
  weeks: ProgressWeek[];
  stages: StageFlow[];
  epics: EpicFlow[];
  people: PersonFlow[];
  sessions: SessionFlow[];
  stages_from: string | null;
  /** When loom's own record starts: weeks before it are unknown, not zero. */
  record_from: string | null;
  /** LOOM-222: review quality and owner time from loom's own review evidence, findings, defects and decisions. */
  review: ReviewFlow;
}

export interface ReviewWeek {
  start: string;
  reviewed: number;
  first_pass: number;
  rounds_median: number | null;
  unreviewed: number;
  escaped: number;
  reverts: number;
  decisions: number;
  wait_median_h: number | null;
  tokens_median: number | null;
  tokens_prs: number;
}
export interface ReviewFlow {
  weeks: ReviewWeek[];
  owner: { id: string; title: string; decisions: number; wait_h: number; open: number }[];
  evals: { evidence_id: string; work_id: string; at: string; reviewer: string; escaped_caught: number; escaped: number; clean_flagged: number; clean: number; tokens: number | null }[];
}

/** `/api/team`: each person's merged and open PRs, counted as Progress counts them. */
export interface TeamPerson {
  id: string;
  name: string;
  logins: string[];
  self: boolean;
  merged_count: number;
  merged: Pr[];
  open_count: number;
}
export interface TeamSession {
  id: string;
  name: string;
  merged_count: number;
  merged: Pr[];
}
export interface Team {
  at: string;
  days: number;
  /** Every PR merged in those days, whoever wrote it: the same total insights count. */
  merged_count?: number;
  /** The merges no person or session holds (bots, outsiders): people, sessions and others add up to merged_count. */
  others_count?: number;
  people: TeamPerson[];
  /** Merges credited to the session that claimed them, not to the person its agents write as. */
  sessions?: TeamSession[];
}

/** LOOM-158 search (`/api/search`, `loom search --json`). */
export type SearchKind =
  | 'item'
  | 'handoff'
  | 'comment'
  | 'evidence'
  | 'decision'
  | 'mistake'
  | 'pr'
  | 'commit'
  | 'message'
  | 'session'
  | 'prompt'
  | 'answer'
  | 'report'
  | 'doc';
export type SearchGroup = 'items' | 'sessions' | 'prs' | 'messages' | 'docs';

export interface SearchRow {
  kind: SearchKind;
  group: SearchGroup;
  id: string;
  title: string;
  target: string;
  snippet: string;
  /** Matched words in `snippet`: [from, len] in characters. */
  marks: [number, number][];
  where: string;
  why: 'id' | 'words' | 'both' | 'similar' | 'mention' | 'recent' | 'phrase';
  score: number | null;
  at: string;
  state: string | null;
  work_id: string | null;
  session: string | null;
  session_id: string | null;
  refs: string[];
  source?: 'owner_words' | 'agent_words';
  more: number;
  /** LOOM-655: on the owner's own message, the start of the agent's reply right after it. */
  reply?: string;
}

/** LOOM-655: `GET /api/search/chat`: the conversation around a message. */
export interface ChatView {
  session_id: string;
  session: string | null;
  lines: { line: number; who: 'you' | 'agent'; text: string; at: string }[];
  focus: number | null;
  account: string | null;
  resume: string;
}

export interface SearchChip {
  kind: 'type' | 'repo' | 'in' | 'by' | 'since' | 'is';
  value: string;
  label: string;
  token: string;
  auto: boolean;
}

/** Whether the meaning leg ran, or why not. */
export type SearchSemantic = 'on' | 'loading' | 'no_model' | 'unsupported' | 'no_serve' | 'failed';

export interface SearchLogStats {
  searches: number;
  zero_results: number;
  rephrased: number;
  clicks: number;
  clicks_below_3: number;
}

export interface SearchResults {
  query: string;
  parsed: { terms: string[]; phrases: string[][]; dropped: string[]; ids: string[]; jump: string | null; chips: SearchChip[] };
  top: SearchRow | null;
  results: SearchRow[];
  groups: { group: SearchGroup; label: string; total: number; rows: SearchRow[]; shown: boolean }[];
  total: number;
  suggestion: string | null;
  relax: SearchChip | null;
  index: { docs: number; chunks: number; embedded: number; waiting: number; lag_s: number | null; semantic: SearchSemantic };
}

export interface SearchPreview {
  id: string;
  kind: SearchKind;
  title: string;
  target: string;
  at: string;
  text: string;
  session_id: string | null;
  session: string | null;
  transcript: string | null;
  transcript_gone: boolean;
  source: 'owner_words' | 'agent_words' | null;
  html: string;
}

/** LOOM-233: review profiles (`/api/review`), each line with the layer it came from. */
export type ReviewTier = 'low' | 'medium' | 'high';
export type ReviewLayer = 'default' | 'repo' | 'board' | 'pointer';
export interface ReviewLine {
  text: string;
  paths?: string[];
  tier?: ReviewTier;
}
export interface ReviewSection {
  heading: string;
  layer: ReviewLayer;
  source: string;
  lines: ReviewLine[];
}
export interface ReviewEdit {
  version: number;
  by: string;
  at: string;
  why: string | null;
  body_md: string;
}
export interface ReviewProfile {
  repo: string;
  name: string;
  layer: ReviewLayer | null;
  files: string[];
  no_clone: boolean;
  sections: ReviewSection[];
  edits: ReviewEdit[];
  editable: boolean;
}

/** LOOM-202: `GET /api/settings`, read-only. */
export interface Settings {
  config: string;
  user_config: string | null;
  guard: { min_free_memory_pct: number; max_swap_gb: number; min_disk_gb: number; max_load_1m: number; wait: string };
  version: string;
  repo_prefixes: string[];
  capacity: CapacityView;
}

export interface CapacityPool {
  sessions: string[];
  builders: number;
  exempt: string[];
}

/** The limits in force (a setting, else loom.toml's default) and the builder pools. */
export interface CapacityView {
  /** The owner's builder ceiling; null means builders follow the machine's measured room. */
  builders: number | null;
  builders_default: number | null;
  heavy: number;
  heavy_default: number;
  pools: Record<string, CapacityPool>;
}

/** Every flow metric over one window, defined once (`kpi::metrics`). */
export interface MetricCounts {
  shipped: number;
  verified: number;
  done: number;
  started: number;
  merged: number;
  released: number;
}

/** `/api/today`: the manager's five questions in sentences. */
export interface Today {
  at: string;
  answers: { question: 'needs_me' | 'shipped' | 'blocked' | 'waits' | 'trend' | 'plans' | 'load' | 'output'; text: string; href: string }[];
  this_week: MetricCounts;
  last_week: MetricCounts;
}

/** How a planned item fits the builder slots free now (`ops::plan::PlanFit`). */
export interface PlanFit {
  size: number;
  deps: string[];
  fits: boolean;
}

/** v3 `/api/now`: the owner cockpit's queue. */
export interface NowCard extends DecisionRow {
  descriptions: string[];
  /** The situation now, in the asker's words (LOOM-306); a pop-up's question carries its own. */
  situation?: string;
  /** Why it matters: what breaks or waits. */
  why: string;
  /** How often another session improved the question in place (`loom decide reword`). */
  reworded: number;
  from_pop_up: boolean;
  also_waiting: string[];
  context: string;
  /** A task's values, each with its own Copy (LOOM-316). */
  fields?: { name: string; value: string }[];
  /** The text before and after the change it is about. */
  diff?: { before: string; after: string };
  /** How the asker checks the task once the owner says Done. */
  verify?: string;
  /** LOOM-645: the asker gave a real why; false when loom filled it in from the item. */
  why_given: boolean;
  /** LOOM-645: the question as a headline: its topic and the sentence that asks. */
  headline: string;
  /** LOOM-645: where it comes from, out of the headline ("From Nami, ITEM-607 landing planning"). */
  origin?: string;
  /** The ask without loom commands (those are in `for_agents`). */
  ask_plain: string;
  /** Loom commands the ask carried: for agents, shown folded. */
  for_agents?: string[];
  /** Who asks, by name. */
  asker: string;
  /** A merge line ("Ready to merge", the owner's look): what its PR gives the owner to judge. */
  merge?: MergeFacts;
  /** When the owner asked for a plainer explanation, until the asker reworded it. */
  explain_asked?: string;
  /** The owner's earlier answers on the same item, or to a decision it names. */
  earlier?: { id: string; what: string; answer: string; at?: string | null }[];
  /** "Its asker ended 30 Nov; the answer still reaches ITEM-525". */
  liveness?: string;
  /** Open three days or more: still needed? Never a gate. */
  still_needed: boolean;
  /** Which acts ask for the owner's system check: approving or dropping a release or prod gate. */
  needs_proof: { approve: boolean; drop: boolean };
}

/** What the PR on a merge line gives the owner to judge. */
export interface MergeFacts {
  pr_url: string;
  pr_label: string;
  pr_title?: string;
  reason: string;
  files_changed?: number;
  review: string;
  review_ok: boolean;
  rounds: number;
  ci: 'green' | 'red' | 'running' | 'none';
  summary?: string[];
  screenshots?: string[];
  /** Which line: 'ready' (the owner merges it) or 'look' (its agent merges it once he says it looks good). */
  line: 'ready' | 'look';
  /** The owner looks at its screenshots before it merges, on either line. */
  look: boolean;
  /** A "Ready to merge" line whose base doesn't require branches to be up to date: what a last-second push does. */
  base_warning?: string;
}
export interface Now {
  away: boolean;
  presence: { away_until?: string; back_at?: string; last_prompt?: string };
  cards: NowCard[];
  needs: Home['needs_me'] & { count: number };
  /** The GitHub sync is stale: why, and the command that fixes it. */
  sync_stalled?: string;
  reach?: Reach;
}

/** v3 `/api/cards`: a live session in plain words. */
export interface SessionCard {
  handle: string;
  session_id: string;
  status: 'working' | 'idle' | 'waiting' | 'resting' | 'quiet';
  item?: { id: string; title: string; stage: string };
  doing: string;
  waiting_on?: string;
  eta?: string;
  subagents: number;
  /** Its live subagents, each with its own item. */
  subs?: { handle: string; kind: string; status: string; item?: { id: string; title: string; stage: string }; doing: string; waiting_on?: string }[];
  tokens_today: number;
  weekly_pct?: number;
  last_seen_at: string;
}

/** v3 owner rules. */
export interface Rule {
  id: string;
  status: 'proposed' | 'active' | 'retired';
  scope: string;
  text: string;
  source: string;
  when_words: string[];
  answer?: string;
  gate?: string;
  added_by: string;
  added_at: string;
  confirmed_by?: string;
  retired_at?: string;
  retired_why?: string;
}

/** What the owner confirms: the words he is shown, and the exact repos, PR or session they stand for. */
export interface Confirmation {
  words: string;
  identity: string;
}

/** v3 runtime settings with where each value came from. */
export interface RuntimeSetting {
  key: string;
  kind: 'duration' | 'count' | 'text' | 'flag' | 'list';
  value: string;
  default: string;
  about: string;
  from: 'default' | 'set';
  set_by?: string;
  set_at?: string;
  why?: string;
  /** A change asks for the owner's system check: who the owner is, money, who merges. */
  needs_proof: boolean;
}

/** LOOM-351: the doc reader. */
export type DocKind = 'markdown' | 'text' | 'code' | 'csv' | 'tsv' | 'image' | 'pdf' | 'html';

export interface DocView {
  path: string;
  name: string;
  dir: string;
  kind: DocKind;
  size: number;
  modified: string | null;
  raw: string;
  html?: string;
  toc?: { level: number; id: string; text: string }[];
  front_matter?: [string, string][];
  text?: string;
  language?: string;
  rows?: string[][];
  truncated: boolean;
}

export interface DocOpened {
  path: string;
  kind: DocKind | null;
  opened_at: string;
  by: string;
  work_id: string | null;
}

export interface DocsRecent {
  roots: string[];
  docs: DocOpened[];
}

/** LOOM-489: an approved plan, live (`GET /api/plans/{id}`). */
export interface PlanFinding {
  id: string;
  check: string;
  severity: 'block' | 'warn';
  item: string | null;
  text: string;
  accepted: boolean;
}
export interface PlanForecast {
  p50: number;
  p85: number;
  items: { key: string; p50: number; p85: number; critical: boolean }[];
  phases: Record<string, [number, number]>;
  critical_path: string[];
  basis: string;
}
export interface LivePlan {
  decision_id: string;
  items: { key: string; title: string; kind: string; phase: string | null; accountable: string | null; child: string | null; stage: string | null }[];
  phases: { key: string; title: string; exit: string; checkpoints: [string, boolean][] }[];
  baseline: PlanForecast | null;
  report: { assignments: { item: string; person: string; why: string }[]; forecast: PlanForecast; findings: PlanFinding[]; blocking: number };
  slip: number | null;
}

/** LOOM-493: the rest of an item's page (`work show --full`). */
export interface ItemFacts {
  commits: { repo: string; sha: string; message: string; at: string | null; by: string | null }[];
  files: string[];
  areas: string[];
  overlaps: Overlap[];
  mistakes: { id: string; kind: string; outcome: string; at: string }[];
  room: Message[];
  /** LOOM-744: `differs` lists what the card says that loom left as it is, or a conflict waiting for an answer. */
  jira: { key: string; url: string; differs?: string[] } | null;
  last_fact_at: string | null;
  stale_hours: number | null;
  stage_set_by: { kind: string; at: string } | null;
  ci: { pr: string; head: string; state: string; passed: number | null; total: number | null; failed: string[]; at: string }[];
  deploys: { revision: string | null; reference: string | null; ok: boolean; at: string }[];
  releases: { id: string; tags: Record<string, string>; at: string; checked: boolean }[];
  rollback: string[];
  no_qa_proof: boolean;
  prereqs: { work: WorkRef; owner: string | null; stage: string }[];
}


/** LOOM-574: one route's timings as the server measured them (`GET /api/perf`). */
export interface RouteTiming {
  route: string;
  count: number;
  p50_ms: number;
  p95_ms: number;
  max_ms: number;
}

export interface PerfSnapshot {
  routes: RouteTiming[];
  at?: string;
}

/** LOOM-589: flow from the stage facts (`GET /api/flow`). */
export interface FlowWeek {
  start: string;
  merged: string[];
  verified: string[];
  prod: string[];
}
export interface CyclePoint {
  id: string;
  title: string;
  at: string;
  hours: number;
}
export interface AgingItem {
  id: string;
  title: string;
  stage: Stage;
  hours: number;
  old: boolean;
}
export interface FlowView {
  weeks: FlowWeek[];
  cycle: CyclePoint[];
  cycle_p50_hours: number | null;
  cycle_p85_hours: number | null;
  aging: AgingItem[];
  forecast: {
    remaining: number;
    p50_days: number | null;
    p85_days: number | null;
    p50_date: string | null;
    p85_date: string | null;
    mix_shift: string | null;
  };
  dora: {
    deploys_per_week: number;
    lead_time_hours: number | null;
    change_failure_rate: number | null;
    recovery_hours: number | null;
    rework_rate: number | null;
  };
  cost: { id: string; title: string; tokens: number; failed_tokens: number; runs: number; failed_runs: number }[];
}

/** LOOM-581/583: the facts behind an item's stage (`GET /api/work/{id}/why`, `loom work why`). */
export interface WhyView {
  id: string;
  title: string;
  stage: Stage;
  stage_since: string | null;
  cause: string | null;
  cause_own: boolean;
  facts: { kind: string; reference: string; what: string; at: string | null; own: boolean; note?: string }[];
  warnings: string[];
}

/** LOOM-589: the owner's daily digest from facts (`GET /api/digest`, `loom digest`). */
export interface DigestLine {
  id: string;
  title: string;
  at: string | null;
  note: string;
}
export interface Digest {
  at: string;
  reached_prod: DigestLine[];
  verified_waiting: DigestLine[];
  blocked: DigestLine[];
  aging_decisions: DigestLine[];
  stale_owned: DigestLine[];
}
export interface BurnUp {
  days: string[];
  scope: number[];
  done: number[];
}

/** LOOM-632: a secret or file a teammate sent the person, waiting to be opened once; never its value. */
export interface TeammateSend {
  id: string;
  kind: 'secret' | 'file' | 'attachment';
  label: string;
  from: string;
  name?: string;
  size: number;
  at: string;
  expires_at: string;
}

/** LOOM-632: a teammate's secret, opened once. */
export interface OpenedSecret {
  id: string;
  label: string;
  from: string;
  value: string;
}
