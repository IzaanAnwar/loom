import fixture from '../../src/lib/hub-fixture.json' with { type: 'json' };
import type { Card, CardComment, CardStory, HistoryEntry, HubBoard, Overview, PersonView } from '../../src/lib/hub-types';

/** A fuller team than the contract fixture, built on it, for the hub page tests and screenshots only. */

const base = fixture.board.cards[0] as Card;
const T = (d: string) => `2026-${d}:00.000Z`;

function card(id: string, over: Partial<Card>): Card {
  return {
    ...base,
    id,
    parent: null,
    modules: [],
    description: '',
    jira_key: null,
    jira_status: null,
    release_notes: '',
    waiting: [],
    paused: null,
    rework: { reopened: 0, review_rounds: 0, rejected_rounds: 0, mistakes_escaped: 0, red_after_merge: 0 },
    at_risk: false,
    risk_reasons: [],
    prs: [],
    parts: [],
    history: [{ at: T('11-27T16:00'), kind: 'created', by: 'lead', text: over.assignee ? `created this card and assigned it to ${over.assignee}` : 'created this card', link: null }],
    closed_at: null,
    labels: [],
    estimate: null,
    jira_wanted: false,
    comment_count: 0,
    links: [],
    blocked_by: [],
    ...over,
  } as Card;
}

const roll = (r: Partial<Card['rollup']>): Card['rollup'] => {
  const v = { planned: 0, building: 0, in_pr: 0, merged: 0, on_qa: 0, qa_verified: 0, in_prod: 0, ...r };
  return { ...v, total: Object.values(v).reduce((a, b) => a + b, 0) };
};

const extra: Card[] = [
  card('TEAM-5', {
    parent: 'TEAM-4',
    title: 'Reminder schedule and send job',
    assignee: 'ana',
    repo: 'acme-api',
    priority: 'high',
    target_date: '2026-12-08',
    column: 'building',
    column_since: T('11-30T15:00'),
    rollup: roll({ building: 1, in_pr: 1 }),
    prs: [{ url: 'https://github.com/acme/acme-api/pull/14', repo: 'acme-api', number: 14, state: 'open', ci: 'pending' }],
    labels: ['email'],
    estimate: 'm',
    jira_key: 'ACME-50',
    jira_status: 'In Progress',
    links: [{ kind: 'blocks', card: 'TEAM-6', title: 'Reminder email templates', done: false }],
  }),
  card('TEAM-7', {
    title: 'Team invites by link',
    description: 'An admin shares one link; whoever opens it joins the workspace after an email check.',
    assignee: 'cy',
    repo: 'acme-app',
    priority: 'medium',
    target_date: '2026-12-19',
    column: 'shaping',
    column_since: T('11-30T09:00'),
    rollup: roll({ planned: 2 }),
    modules: ['TEAM-8', 'TEAM-9'],
    jira_key: 'ACME-52',
    jira_status: 'To Do',
    labels: ['onboarding'],
  }),
  card('TEAM-8', { parent: 'TEAM-7', title: 'Invite link API', assignee: 'cy', repo: 'acme-api', column: 'shaping', column_since: T('11-30T09:00'), rollup: roll({ planned: 1 }) }),
  card('TEAM-9', { parent: 'TEAM-7', title: 'Join page', assignee: 'dee', repo: 'acme-app', column: 'shaping', column_since: T('11-30T09:00'), rollup: roll({ planned: 1 }) }),
  card('TEAM-10', {
    title: 'Usage export as CSV',
    assignee: 'dee',
    repo: 'acme-app',
    priority: 'low',
    target_date: '2026-12-15',
    column: 'on_qa',
    column_since: T('11-30T18:00'),
    rollup: roll({ on_qa: 1, qa_verified: 1 }),
    prs: [{ url: 'https://github.com/acme/acme-app/pull/91', repo: 'acme-app', number: 91, state: 'merged', ci: null }],
    forecast: { p50: '2026-12-03', p85: '2026-12-05', sample_size: 31, thin: false, basis: 'approved plan, measured pace', at: T('12-01T09:00') },
  }),
  card('TEAM-3', {
    title: 'Two-factor sign-in',
    assignee: 'ana',
    repo: 'acme-app',
    priority: 'urgent',
    target_date: '2026-11-29',
    column: 'verified',
    column_since: T('11-29T10:00'),
    rollup: roll({ qa_verified: 3 }),
    release_notes: 'Turn on the TOTP flag after acme-app deploys.',
    labels: ['security'],
    estimate: 'l',
  }),
  card('TEAM-2', {
    title: 'Invoice PDF footer',
    assignee: 'bo',
    repo: 'acme-app',
    priority: 'low',
    column: 'shipped',
    column_since: T('11-28T12:00'),
    rollup: roll({ in_prod: 2 }),
    closed_at: T('11-28T12:00'),
  }),
  card('TEAM-11', {
    title: 'Audit log retention setting',
    assignee: null,
    repo: 'acme-api',
    priority: 'medium',
    target_date: null,
    column: 'shaping',
    column_since: T('12-01T08:00'),
    rollup: roll({}),
    forecast: null,
  }),
];

const cards = [...(fixture.board.cards as Card[]), ...extra];
cards.find((c) => c.id === 'TEAM-6')!.parent = 'TEAM-4';

export const board: HubBoard = {
  at: fixture.board.at,
  cards,
  people: [
    { id: 'ana', name: 'Ana' },
    { id: 'bo', name: 'Bo' },
    { id: 'cy', name: 'Cy' },
    { id: 'dee', name: 'Dee' },
  ],
  repos: ['acme-api', 'acme-app'],
  labels: ['billing', 'email', 'onboarding', 'security'],
  jira_project: 'ACME',
  jira_site: 'acme.atlassian.net',
};

/** The feature's full story for the panel screenshot: a thread, links and a history across several days. */
const feature = cards.find((c) => c.id === 'TEAM-4')!;
feature.description =
  'Customers get a reminder **30, 7 and 1 day** before a renewal, by email.\n\n- The 1-day reminder names the amount\n- Nobody gets one for a cancelled plan';
const featureComments: CardComment[] = [
  { id: 'CC-1', by: 'bo', at: T('11-29T11:00'), edited_at: null, body: 'The 1-day reminder needs the **new template**; see TEAM-6.' },
  { id: 'CC-2', by: 'lead', at: T('11-30T09:12'), edited_at: T('11-30T09:20'), body: 'Agreed. Ship the 30 and 7 day ones first if the vendor is slow.' },
];
feature.links = [
  { kind: 'relates', card: 'TEAM-3', title: 'Two-factor sign-in', done: false },
  { kind: 'blocks', card: 'TEAM-10', title: 'Usage export as CSV', done: false },
];
const featureHistory: HistoryEntry[] = [
  { at: T('12-01T09:40'), kind: 'ci', by: 'ana', text: 'reported CI passed on acme-api#14 at 9a1b2c3 (module TEAM-5)', link: 'https://github.com/acme/acme-api/pull/14' },
  { at: T('12-01T09:20'), kind: 'review', by: 'ana', text: 'reported review round 2 on acme-api#14 (module TEAM-5)', link: 'https://github.com/acme/acme-api/pull/14' },
  { at: T('12-01T09:05'), kind: 'review', by: 'ana', text: 'reported changes requested on acme-api#14 (module TEAM-5)', link: 'https://github.com/acme/acme-api/pull/14' },
  { at: T('12-01T08:30'), kind: 'ci', by: 'ana', text: 'reported CI failed on acme-api#14 at 77e0f1d (module TEAM-5)', link: 'https://github.com/acme/acme-api/pull/14' },
  { at: T('11-30T16:10'), kind: 'ci', by: 'ana', text: 'reported CI passed on acme-app#88 at 4f2a9c1', link: 'https://github.com/acme/acme-app/pull/88' },
  { at: T('11-30T15:00'), kind: 'pr', by: 'ana', text: 'opened PR acme-app#88', link: 'https://github.com/acme/acme-app/pull/88' },
  { at: T('11-30T15:00'), kind: 'stage', by: 'ana', text: 'moved ENG-31 to In PR', link: null },
  { at: T('11-30T09:12'), kind: 'comment', by: 'lead', text: 'commented', link: null },
  { at: T('11-29T11:00'), kind: 'comment', by: 'bo', text: 'commented', link: null },
  { at: T('11-29T10:00'), kind: 'labels', by: 'lead', text: 'added the labels billing, email', link: null },
  { at: T('11-29T10:00'), kind: 'estimate', by: 'lead', text: 'set the size to L', link: null },
  { at: T('11-28T09:05'), kind: 'jira', by: null, text: 'created Jira story ACME-50', link: null },
  { at: T('11-28T09:00'), kind: 'split', by: 'lead', text: 'split into TEAM-5 and TEAM-6, each with a Jira story', link: null },
  { at: T('11-27T16:20'), kind: 'edited', by: 'lead', text: 'set the target date to 2026-12-12', link: null },
  { at: T('11-27T16:00'), kind: 'jira', by: 'lead', text: 'linked Jira story ACME-41', link: null },
  { at: T('11-27T16:00'), kind: 'created', by: 'lead', text: 'created this card and assigned it to ana', link: null },
];
// The board carries the newest lines and a count; the panel reads the rest (`story`).
feature.history = featureHistory.slice(0, 10);
feature.comment_count = featureComments.length;

/** `GET /hub/api/outcomes/{id}/story`: the card with its whole history and its comments. */
export function story(id: string): CardStory | undefined {
  const c = cards.find((x) => x.id === id);
  if (!c) return undefined;
  return c === feature ? { card: c, history: featureHistory, comments: featureComments } : { card: c, history: c.history, comments: [] };
}

export const overview: Overview = {
  ...(fixture.overview as Overview),
  shipped_this_week: [{ id: 'TEAM-2', title: 'Invoice PDF footer', assignee: 'bo', column: 'shipped' }],
  ci: [
    ...(fixture.overview.ci as Overview['ci']),
    { repo: 'acme-api', branch: 'main', head_sha: '9a1b2c3d4e', red_on_head: false, failing: [], oldest_running: null, reported_by: 'bo', at: T('12-01T09:40') },
  ].filter((c, i, a) => a.findIndex((x) => x.repo === c.repo) === i),
  cost_week: {
    tokens: 31_900_000,
    cost_usd: 104.9,
    by_person: [
      { person: 'ana', tokens: 11_000_000, cost_usd: 39.2 },
      { person: 'bo', tokens: 7_400_000, cost_usd: 22.2 },
      { person: 'cy', tokens: 5_200_000, cost_usd: 16.1 },
      { person: 'dee', tokens: 8_300_000, cost_usd: 27.4 },
    ],
  },
};

export const people: PersonView[] = [
  ...(fixture.people as PersonView[]),
  {
    id: 'cy',
    name: 'Cy',
    commitments: ['TEAM-7', 'TEAM-8'],
    waits_on_them: [],
    live_sessions: 0,
    sessions_at: T('12-01T09:30'),
    other_work: [],
    usage_week: { tokens: 5_200_000, cost_usd: 16.1 },
    last_seen: T('12-01T09:30'),
  },
  {
    id: 'dee',
    name: 'Dee',
    commitments: ['TEAM-9', 'TEAM-10'],
    waits_on_them: [{ kind: 'person', who: 'dee', what: 'Review of acme-app #91', since: T('11-30T19:00'), card: 'TEAM-10' }],
    live_sessions: 2,
    sessions_at: T('12-01T09:55'),
    other_work: [{ work_id: 'ENG-58', title: 'Upgrade the test runner', stage: 'building', since: T('12-01T08:10'), repo: 'acme-app' }],
    usage_week: { tokens: 8_300_000, cost_usd: 27.4 },
    last_seen: T('12-01T09:55'),
  },
];

export const me = { id: 'lead', name: 'Lead' };
export const tokens = [
  { id: 'tok-1', name: 'Work laptop', created_at: T('11-20T10:00'), last_used_at: T('12-01T09:58'), revoked_at: null },
  { id: 'tok-2', name: 'Old laptop', created_at: T('10-02T10:00'), last_used_at: T('10-30T10:00'), revoked_at: T('11-01T10:00') },
];
export const sealed = [
  { send_id: 's1', kind: 'secret', label: 'Staging database password', from_person: 'ana', to_person: 'lead', size: 64, sent_at: T('12-01T08:30'), taken_at: null, expired_at: null },
  { send_id: 's2', kind: 'file', label: 'Load test results', from_person: 'lead', to_person: 'dee', size: 20480, sent_at: T('11-30T16:00'), taken_at: T('11-30T16:20'), expired_at: null },
];
export const report = { day: '2026-12-01', text: 'One card shipped this week; one is at risk; one decision waits on Bo.' };
