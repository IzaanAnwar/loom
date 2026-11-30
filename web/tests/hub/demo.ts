import fixture from '../../src/lib/hub-fixture.json' with { type: 'json' };
import type { Card, HubBoard, Overview, PersonView } from '../../src/lib/hub-types';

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
    history: [{ at: T('11-27T16:00'), kind: 'created', by: 'lead', text: `created and assigned to ${over.assignee ?? 'nobody'}` }],
    closed_at: null,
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
};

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
