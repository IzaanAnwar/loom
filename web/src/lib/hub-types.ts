// The JSON shapes of the hub's team API (`loom hub serve`, Rust: src/hub/cards.rs, src/hub/charts.rs). Every read
// below has a filled example in hub-fixture.json, keyed by endpoint; a Rust test checks the API returns the same
// fields. Cards move only by the facts laptops send, never by hand.

import type { Stage } from './types';

export type { Stage };

/** A card's column, from facts, in this precedence: shipped, verified, on_qa, waiting, building, shaping. */
export type Column = 'shaping' | 'building' | 'waiting' | 'on_qa' | 'verified' | 'shipped';
export const COLUMNS: Column[] = ['shaping', 'building', 'waiting', 'on_qa', 'verified', 'shipped'];
export type Priority = 'urgent' | 'high' | 'medium' | 'low' | 'none';

export interface PersonRef {
  id: string;
  name: string | null;
}

/** What a card or a person waits on: a person (a teammate's item or answer), the owner (a decision only the laptop's
 *  owner makes) or something outside (a vendor, CI, a release). */
export interface Wait {
  kind: 'person' | 'owner' | 'external';
  /** A person id for `person` and `owner`; a short name of the thing for `external` ("CI", "vendor", "release"). */
  who: string;
  /** What exactly: the decision's question, the teammate's item, the blocker's note. */
  what: string;
  since: string;
}

/** What a paused card waits for. It leaves Waiting on its own once `met_at` is set. */
export interface Pause {
  kind: 'release' | 'decision' | 'card';
  /** A repo for `release`, `<person>:<D-n>` for `decision`, a card id for `card`. */
  ref: string;
  /** `release`: released (the repo's next prod release); `decision`: answered; `card`: merged, verified or shipped. */
  until: 'released' | 'answered' | 'merged' | 'verified' | 'shipped';
  /** "TEAM-3 shipped", "the next prod release of acme-app", "ana's D-12 answered". */
  text: string;
  since: string;
  by: string;
  met_at: string | null;
}

/** The parts under a card by stage: every laptop item that rolls up into it (modules' parts included). */
export interface Rollup {
  planned: number;
  building: number;
  in_pr: number;
  merged: number;
  on_qa: number;
  qa_verified: number;
  in_prod: number;
  total: number;
}

export interface Rework {
  /** Parts that went back to an earlier stage after getting further. */
  reopened: number;
  /** Review rounds over the card's merged changes. */
  review_rounds: number;
  /** Times the owner answered no on a gate or approval under the card. */
  rejected_rounds: number;
  mistakes_escaped: number;
  /** Merged changes whose CI went red on the target branch after the merge. */
  red_after_merge: number;
}

/** The finish range the assignee's laptop forecasts (its plan, else its measured throughput). */
export interface Forecast {
  /** YYYY-MM-DD. */
  p50: string;
  p85: string;
  /** How many finished items the forecast samples. */
  sample_size: number;
  /** Too little history to trust: show it greyed. */
  thin: boolean;
  /** "approved plan, measured pace", "throughput of the last 8 weeks". */
  basis: string;
  at: string;
}

export interface CardPr {
  url: string;
  repo: string | null;
  number: number | null;
  state: 'open' | 'draft' | 'merged' | 'closed';
  /** Only while the PR is open: after the merge it is always null. */
  ci: 'passing' | 'failing' | 'pending' | null;
}

/** One laptop item under a card: never its title (agents' small items stay on the laptop). */
export interface Part {
  person: string;
  /** The item's first id, which links and matches use. */
  work_id: string;
  /** What its owner's laptop shows it as after `loom work rekey`; show this when present. */
  label?: string;
  repo: string | null;
  stage: Stage;
  since: string;
}

/** One line of a card's history. `created` to `resumed`, `labels`, `estimate`, `comment`, `link` and `jira` are what
 *  people (or the hub's Jira sync, `by` null) did on the hub; `stage`, `pr`, `review`, `ci` and `release` come from
 *  the laptops' facts. */
export interface HistoryEntry {
  at: string;
  kind:
    | 'created'
    | 'assigned'
    | 'edited'
    | 'split'
    | 'paused'
    | 'resumed'
    | 'labels'
    | 'estimate'
    | 'comment'
    | 'link'
    | 'jira'
    | 'stage'
    | 'pr'
    | 'review'
    | 'ci'
    | 'release';
  /** Who did it on the hub; for a fact, whose laptop said so; null for the hub itself. */
  by: string | null;
  text: string;
  /** The PR it is about (https only). */
  link: string | null;
}

/** A card's size. */
export type Size = 'xs' | 's' | 'm' | 'l' | 'xl';
export const SIZES: Size[] = ['xs', 's', 'm', 'l', 'xl'];

/** A comment on a card; only its author edits or deletes it. */
export interface CardComment {
  id: string;
  by: string;
  at: string;
  edited_at: string | null;
  /** Markdown, rendered by the server's sanitiser. */
  body: string;
}

/** A link to another card, from this card's side (both cards show it). */
export interface CardLink {
  kind: 'blocks' | 'blocked_by' | 'relates';
  card: string;
  title: string;
  /** The other card shipped or closed: a block by it no longer holds. */
  done: boolean;
}

/** A commitment on the hub (TEAM-n): a feature, or a module of one (`parent`). */
export interface Card {
  id: string;
  parent: string | null;
  /** Its modules' ids, in order. */
  modules: string[];
  title: string;
  description: string;
  priority: Priority;
  /** YYYY-MM-DD. */
  target_date: string | null;
  assignee: string | null;
  repo: string | null;
  jira_key: string | null;
  jira_status: string | null;
  /** Free text, such as the deploy order across repos. */
  release_notes: string;
  column: Column;
  /** When the card reached its column, as the facts say. */
  column_since: string;
  /** Open waits, oldest first. */
  waiting: Wait[];
  paused: Pause | null;
  rollup: Rollup;
  rework: Rework;
  forecast: Forecast | null;
  /** Not shipped and past its target date, or its P85 lands after it. */
  at_risk: boolean;
  risk_reasons: string[];
  prs: CardPr[];
  parts: Part[];
  /** The newest lines only (at most 10, newest first); the panel reads the whole history with `CardStory`. */
  history: HistoryEntry[];
  created_by: string;
  created_at: string;
  closed_at: string | null;
  /** Closed by hand without shipping (in Shipped), or cancelled (off the board's columns), and why. */
  ended: 'closed' | 'cancelled' | null;
  end_reason: string | null;
  /** Lowercase, sorted. */
  labels: string[];
  estimate: Size | null;
  /** A Jira story was asked for and the hub's sync hasn't made it yet. */
  jira_wanted: boolean;
  /** Comments not deleted; the panel reads them with `CardStory`. */
  comment_count: number;
  links: CardLink[];
  /** Cards not yet shipped that block this one. */
  blocked_by: string[];
}

/** `GET /hub/api/outcomes/{id}/story`: one card with its whole history (newest first; every line people made on
 *  the hub kept, CI collapsed to the latest per PR head) and its comments (oldest first). The panel reads it when it
 *  opens; comment and link writes answer with it. */
export interface CardStory {
  card: Card;
  history: HistoryEntry[];
  comments: CardComment[];
}

/** `GET /hub/api/cards`: every open card and those shipped in the last 14 days. */
export interface HubBoard {
  at: string;
  cards: Card[];
  people: PersonRef[];
  repos: string[];
  /** Every label on the cards, for the board's filter. */
  labels: string[];
  /** The Jira project the hub makes stories in; null: no Jira on this hub. */
  jira_project: string | null;
  /** The Jira site keys open on (`acme.atlassian.net`), once the sync has run. */
  jira_site: string | null;
}

/** An item under no card, as its owner's laptop names it. */
export interface OtherWork {
  work_id: string;
  label?: string;
  title: string;
  stage: Stage;
  since: string;
  repo: string | null;
}

/** A question an agent asked its person (the laptop's owner). Never its answer's value. */
export interface OwnerDecision {
  /** `<person>:<D-n>`; the same question asked twice is one row (`also`). */
  id: string;
  person: string;
  text: string;
  /** The repo or product it is about. */
  product: string | null;
  card: string | null;
  asked_at: string;
  answered_at: string | null;
  age_secs: number;
  /** The other ids of the same question. */
  also: string[];
}

export interface Usage {
  tokens: number;
  cost_usd: number;
}

/** `GET /hub/api/people`: everyone on the hub, alphabetical. */
export interface PersonView {
  id: string;
  name: string | null;
  /** Cards assigned to them. */
  commitments: string[];
  /** What waits on them: owner decisions and teammates' waits. */
  waits_on_them: (Wait & { card: string | null })[];
  /** Agent sessions live on their laptop at its last pass. */
  live_sessions: number;
  sessions_at: string | null;
  other_work: OtherWork[];
  usage_week: Usage;
  /** Their laptop's last fact. */
  last_seen: string | null;
}

export interface CardRef {
  id: string;
  title: string;
  assignee: string | null;
  column: Column;
}

export interface RepoRelease {
  repo: string;
  /** Items QA verified and not in prod, oldest first. */
  waiting: { card: string; person: string; work_id: string; label?: string; since: string; age_secs: number }[];
  oldest_secs: number;
}

export interface CiHealth {
  repo: string;
  /** The target branch the newest merge went into. */
  branch: string | null;
  head_sha: string | null;
  red_on_head: boolean;
  /** Failing workflows on that head. */
  failing: string[];
  /** The oldest run still queued or running on a recent merge, with its age. */
  oldest_running: { workflow: string; status: 'queued' | 'in_progress'; since: string; age_secs: number } | null;
  /** Which laptop said so, and when. */
  reported_by: string;
  at: string;
}

/** `GET /hub/api/overview`: one screen for management. */
export interface Overview {
  at: string;
  shipped_this_week: CardRef[];
  at_risk: (CardRef & { reasons: string[] })[];
  owner_decisions: OwnerDecision[];
  external_waits: (Wait & { card: string })[];
  person_waits: (Wait & { card: string })[];
  verified_not_released: RepoRelease[];
  ci: CiHealth[];
  /** This week (Monday 00:00 UTC on), alphabetical by person, never ranked. */
  cost_week: Usage & { by_person: (Usage & { person: string })[] };
}

/** One series per person (alphabetical), a value per week. */
export interface PersonSeries {
  person: string;
  values: number[];
}

/** `GET /hub/api/charts?weeks=12`: team insights by week. No story points, velocity or lines of code. */
export interface HubInsights {
  at: string;
  /** Monday 00:00 UTC of each week, oldest first. */
  weeks: string[];
  flow: {
    /** Items reaching QA verified, per person per week (stack for the team). */
    verified: PersonSeries[];
    /** Items reaching prod, per person per week. */
    shipped: PersonSeries[];
    /** Median hours from first build to QA verified and to prod, of items finishing that week. */
    start_to_verified_h: (number | null)[];
    start_to_prod_h: (number | null)[];
  };
  waits: {
    /** Now: open owner decisions and owed reviews per person, alphabetical. */
    queue: { person: string; decisions: number; reviews: number; oldest_secs: number | null }[];
    /** Hours agents waited on people's answers, per week. */
    agent_wait_h: number[];
    agent_wait_h_by_person: PersonSeries[];
  };
  stability: {
    merged: number[];
    reverts: number[];
    mistakes_escaped: number[];
    flaky_tests: number[];
    red_after_merge: number[];
  };
  rework: {
    /** Mean review rounds per merged change; null in a week without merges. */
    review_rounds: (number | null)[];
    reopened: number[];
    rejected_rounds: number[];
    /** The owner's reasons on rejected rounds, newest first, at most 50. */
    reasons: { at: string; person: string; card: string | null; text: string }[];
  };
  cost: {
    /** Per card in the window, costliest first. */
    per_card: { card: string; title: string; tokens: number; cost_usd: number; merged: number }[];
    /** Estimated cost per merged change, per week. */
    per_merged_change_usd: (number | null)[];
    /** Second view: per person per week, alphabetical, never ranked. */
    tokens_by_person: PersonSeries[];
    cost_usd_by_person: PersonSeries[];
    /** Per model over the window. */
    models: { model: string; tokens: number; cost_usd: number }[];
  };
}

// ---- writes (signed-in people, same origin)

/** `POST /hub/api/outcomes`: a new card, landing on the assignee's laptop as an item. */
export interface CardCreate {
  title: string;
  parent?: string | null;
  description?: string;
  priority?: Priority;
  target_date?: string | null;
  assignee?: string | null;
  repo?: string | null;
  jira_key?: string | null;
  release_notes?: string;
  labels?: string[];
  estimate?: Size | null;
  /** Ask the hub's Jira sync for a story (needs `jira_project`). */
  jira_story?: boolean;
}

/** `POST /hub/api/outcomes/{id}/split` (laptops: `/hub/v1/...`, `loom link split`): modules of a feature, each a
 *  card of its own, with one Jira story each when `jira_stories`. Returns the new cards. */
export interface CardSplit {
  modules: Omit<CardCreate, 'parent'>[];
  jira_stories?: boolean;
}

/** `POST /hub/api/outcomes/{id}/assign` (assignee null: unassigned). */
export interface CardAssign {
  assignee: string | null;
}

/** `PATCH /hub/api/outcomes/{id}`: only the fields sent change; `pause: null` resumes it. Returns the card. */
export interface CardEdit {
  title?: string;
  description?: string;
  priority?: Priority;
  target_date?: string | null;
  repo?: string | null;
  /** A key of the hub's Jira project or one it allows (`--jira-projects`); any other is refused. */
  jira_key?: string | null;
  /** The key the editor saw (null: none and no story asked for); a card changed since is refused. */
  expect_jira_key?: string | null;
  release_notes?: string;
  pause?: { kind: Pause['kind']; ref: string; until: Pause['until'] } | null;
  /** The whole new set. */
  labels?: string[];
  estimate?: Size | null;
  /** true asks the hub's Jira sync for a story; false takes the ask back. */
  jira_story?: boolean;
  /** Cancel the card, with why: it leaves the columns and its owner's laptop item is cancelled. */
  cancel?: string;
  /** Close it as done without shipping, with why. */
  close?: string;
}

/** `POST /hub/api/outcomes/{id}/comments`, and `PATCH .../comments/{cid}` by its author (`DELETE` removes it).
 *  Each returns the card's `CardStory`. */
export interface CommentPostHub {
  body: string;
}

/** `POST /hub/api/outcomes/{id}/links` (`DELETE .../links/{other}` removes it). Returns the card's `CardStory`;
 *  a `blocks` link that would close a loop is refused. */
export interface CardLinkPost {
  kind: CardLink['kind'];
  card: string;
}
