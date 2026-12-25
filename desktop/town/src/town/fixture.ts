// Fixed towns for the test page and the screenshots, in loom's own shapes: the designer's town of 24 Dec (6
// homes, 12 helpers) and a generated big town (200 residents). The app never uses these.
import type { HallLaw, NeedRow, NeedsYou } from './transport';
import type { BlockView, DistrictView, HallView, LetterView, PlaqueDetail, PlaqueView, ResidentStatus, ResidentView, TownSnapshot } from './types';

export const LOT_W = 10.5;

/** The fixed day the fixtures describe, Thu 24 Dec at 10:30 local time, in epoch seconds. */
export const FIXTURE_AT = new Date(2026, 11, 24, 10, 30).getTime() / 1000;
const minsAgo = (m: number) => FIXTURE_AT - m * 60;
/** A time `m` minutes before the fixture's moment, as loom sends times: ISO. */
const isoAgo = (m: number) => new Date((FIXTURE_AT - m * 60) * 1000).toISOString();
const DAY = 24 * 60;

const lotAt = (d: DistrictView, i: number) => ({ x: d.x + (i - (d.lots - 1) / 2) * LOT_W, z: d.z, pinned: false });

const DISTRICTS: DistrictView[] = [
  { id: 'loom', name: 'Loom', hue: '#4A80DD', x: -33, z: -14, pinned: false, lots: 2, shipped: 31, review: 5, landed: 4 },
  { id: 'beacon', name: 'Beacon', hue: '#E15D6A', x: 31, z: -14, pinned: false, lots: 3, shipped: 23, review: 3, landed: 2 },
  { id: 'weft', name: 'Weft', hue: '#8C67D6', x: -33, z: 16, pinned: false, lots: 2, shipped: 6, review: 1, landed: 0 },
  { id: 'qd', name: 'QuickerDomain', hue: '#2FA7A0', x: 33, z: 16, pinned: false, lots: 2, shipped: 4, review: 1, landed: 1 },
  { id: 'cdb', name: 'ColumnarDB', hue: '#C9A13B', x: -11, z: 24, pinned: false, lots: 1, shipped: 9, review: 2, landed: 0 },
];

type H = [name: string, role: string, work: string, status: ResidentStatus, action: string];

const SESSIONS: { name: string; district: string; lot: number; runtime: string; status: ResidentStatus; action: string; work: string; needs: number; letters?: number; block?: string; helpers: H[] }[] = [
  { name: 'Kai', district: 'beacon', lot: 0, runtime: 'claude', status: 'busy', action: 'reading git history for BEA-939', work: 'BEA-939', needs: 7, helpers: [
    ['Dara', 'reviewer', 'BEA-939', 'busy', 'reading the alarm rules diff'],
    ['Fenn', 'builder', 'BEA-974', 'busy', 'running tests for BEA-974'],
    ['Lio', 'research', 'BEA-996', 'idle', 'done reading prod monitor config'],
  ] },
  { name: 'Shiro', district: 'beacon', lot: 1, runtime: 'claude', status: 'idle', action: 'updated loom', work: 'BEA-943', needs: 2, helpers: [] },
  { name: 'Haru', district: 'loom', lot: 0, runtime: 'claude', status: 'idle', action: 'read code for LM-12', work: 'LM-12', needs: 1, block: 'slot', helpers: [
    ['Bram', 'builder', 'LM-12', 'busy', 'editing stage.ts'],
    ['Juno', 'builder', 'LM-14', 'busy', 'updating loom'],
    ['Tove', 'builder', 'LM-17', 'busy', 'writing room_near.rs'],
    ['Otto', 'builder', 'LM-19', 'waiting', 'running a command for LM-19'],
    ['Pia', 'builder', 'BEA-50', 'waiting', 'updating loom'],
    ['Wren', 'research', 'LM-23', 'busy', 'running a script for LM-23'],
    ['Yuki', 'designer', 'LM-23', 'busy', 'reading code for LM-23'],
    ['Rumi', 'reviewer', 'LM-12', 'busy', 'reading git history for LM-12'],
  ] },
  { name: 'Kaze', district: 'weft', lot: 0, runtime: 'claude', status: 'waiting', action: 'waiting for CI on WF-20', work: 'WF-20', needs: 0, letters: 3, block: 'ci', helpers: [] },
  { name: 'Sora', district: 'qd', lot: 0, runtime: 'codex', status: 'busy', action: 'editing checkout.ts for QK-14', work: 'QK-14', needs: 0, helpers: [['Ilse', 'qa', 'QK-14', 'busy', 'running the checkout test']] },
  { name: 'Ren', district: 'cdb', lot: 0, runtime: 'claude', status: 'dark', action: 'running tests for CD-41', work: 'CD-41', needs: 0, helpers: [] },
];

const BLOCKS: BlockView[] = [
  { id: 'slot', kind: 'slot', title: '1 builder waits for a free slot · 6 of 6 in use', stops: ['s-haru'], since: isoAgo(104), root: 'slot', severity: 'slows', blast: { residents: 1, stopped: 1, since: minsAgo(26) }, district: 'loom', facts: [],
    clears: [{ label: 'Allow one more builder', op: 'capacity.set', args: { builders: 7, why: 'from the town: builders queued' }, act: 'ordinary', proof: false, who: 'owner', effect: 'builders 6 → 7' }] },
  { id: 'ci', kind: 'ci', title: 'CI stopped in weft: GitHub refused to start the jobs of #20' , stops: ['s-kaze'], since: isoAgo(250), root: 'ci', severity: 'stops', blast: { residents: 1, stopped: 1, since: minsAgo(232) }, district: 'weft', facts: [],
    clears: [{ label: 'Open GitHub billing', op: 'open.url', args: { url: 'https://github.com/settings/billing' }, act: 'ordinary', proof: false, who: 'owner' }] },
  { id: 'ask:D-12', kind: 'ask', title: 'D-12 waits on you: add weftco/weft-cli to the synced repos', stops: ['s-kai'], holder: 'owner', since: isoAgo(32), root: 'ask:D-12', severity: 'stops', blast: { residents: 1, stopped: 1, since: minsAgo(32) }, facts: [],
    clears: [
      { label: 'Answer D-12', op: 'decision.card', args: { id: 'D-12' }, act: 'ordinary', proof: false, who: 'owner' },
      { label: 'Make it a law', op: 'town.law.make', args: { kind: 'config:gh.repos@weftco', from: ['D-12'] }, act: 'grant', proof: true, who: 'owner', effect: 'Agents may add repos of weftco to what loom syncs, a new [gh.repos] line each; they never change or remove one' },
    ] },
];

function residentsOf(sessions: typeof SESSIONS, districts: DistrictView[]): ResidentView[] {
  const out: ResidentView[] = [];
  for (const s of sessions) {
    const d = districts.find((x) => x.id === s.district)!;
    const id = `s-${s.name.toLowerCase()}`;
    out.push({ id, kind: 'session', name: s.name, full_name: s.name, handle: s.name, runtime: s.runtime, district: d.id, lot: lotAt(d, s.lot), status: s.status, action: s.action, action_at: minsAgo(1 + (hashOf(id) % 9)), work: s.work,
      needs_you: s.needs || undefined, letters: s.letters, block: s.block, look_seed: hashOf(id) });
    s.helpers.forEach(([name, role, work, status, action], seat) =>
      out.push({ id: `${id}/${name.toLowerCase()}`, kind: 'helper', name, full_name: `${name} ${s.name}`, handle: `${s.name}/${role}-${seat + 1}`, role, runtime: s.runtime, parent: id, district: d.id, seat, status, action, action_at: minsAgo(hashOf(name) % 6), work, look_seed: hashOf(name) }));
  }
  return out;
}

/** The hall's laws as `town.laws` answers them: one standing, one revoked. */
export function fixtureLaws(): HallLaw[] {
  return [
    { id: 'L-1', kind: 'config:gh.repos@weftco', label: 'Agents may add repos of weftco to what loom syncs', made_at: isoAgo(2 * DAY + 16), uses: 3, last_used: isoAgo(88), receipts: [{ at: isoAgo(88), what: 'gh.repos.weft-cli = "weftco/weft-cli"' }] },
    { id: 'L-2', kind: 'config:guard.min_disk_gb', label: 'Agents may lower the disk start floor to 4 GB', made_at: isoAgo(3 * DAY + 950), uses: 0, revoked_at: isoAgo(DAY + 135), receipts: [] },
  ];
}

/** The hall as loom sends it, with `laws` its law list. */
function hall(laws: HallLaw[]): HallView {
  return {
    laws: laws.map(({ receipts: _, ...l }) => l),
    throttle: { on: false },
    builders: { live: 6, limit: 6, queued: 1, ceiling: 6 },
    yard: { slots: 1, used: 1, spent: 12, budget: 72, next_drop_at: new Date((FIXTURE_AT + 3.5 * 3600) * 1000).toISOString(), push: false },
  };
}

function hashOf(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** The designer's town on Thu 24 Dec at 10:30. */
export function smallTown(): TownSnapshot {
  return {
    cursor: { epoch: 'fixture', seq: 1, tick: 1, v: 1 },
    summary: { homes: 6, helpers: 12, need_you: NEEDS.length, letters: LETTERS.length, laws: 1, plaques: PLAQUES.length, yard: 1, disk_free_gb: 41, light: 'day',
      everyone: { from: 'Kai', text: 'QA is reserved today from 10:45 to 11:45 UTC for the first load test.', at: isoAgo(109) } },
    districts: DISTRICTS.map((d) => ({ ...d })),
    residents: residentsOf(SESSIONS, DISTRICTS),
    blocks: BLOCKS.map((b) => ({ ...b })),
    letters: LETTERS.map((l) => ({ ...l })),
    hall: hall(fixtureLaws()),
    yard: [
      { id: 'Y-3', repo: 'loom', branch: 'yard/juno/sky-shader-lut', by: 'Juno', opened_at: isoAgo(800), expires_at: isoAgo(800 - 3 * DAY), state: 'open' },
      { id: 'Y-2', repo: 'weft', branch: 'yard/dara/faster-diff', by: 'Dara', opened_at: isoAgo(DAY + 1228), expires_at: isoAgo(1228 - 2 * DAY), state: 'promoted', work: 'WF-24' },
    ],
    plaques: PLAQUES.map((p) => ({ ...p })),
  };
}

/** Letters on their way to Kaze, who waits on CI: as many as its mailbox shows. */
const LETTERS: LetterView[] = [
  { id: 'M-881', to: 's-kaze', from: 's-haru', state: 'offered', at: isoAgo(14), via: 'at its next tool call', text: 'Can you rebase WF-20 once CI is back?' },
  { id: 'M-884', to: 's-kaze', from: 's-kai', state: 'queued', at: isoAgo(9), text: 'The weft-cli repo is synced now' },
  { id: 'M-887', to: 's-kaze', from: 's-sora', state: 'queued', at: isoAgo(3), text: 'QK-14 needs the new diff API' },
];

const PLAQUES: PlaqueView[] = [
  { id: 'p-ash', name: 'Ash', full_name: 'Ash Haru', role: 'builder', of: 'Haru', from: isoAgo(5 * DAY), to: isoAgo(2 * DAY), prs: 2, items: 1, built: 'LM-19 disk floors · 2 PRs merged' },
  { id: 'p-mira', name: 'Mira', full_name: 'Mira Haru', role: 'reviewer', of: 'Haru', from: isoAgo(4 * DAY), to: isoAgo(DAY + 120), prs: 0, items: 0, built: '14 reviews, 6 bugs caught' },
  { id: 'p-nico', name: 'Nico', full_name: 'Nico Haru', role: 'builder', of: 'Haru', from: isoAgo(2 * DAY), to: isoAgo(DAY + 300), prs: 1, items: 1, built: 'the round-4 office prototype · 1 PR merged' },
  { id: 'p-elm', name: 'Elm', full_name: 'Elm Haru', role: 'research', of: 'Haru', from: isoAgo(3 * DAY), to: isoAgo(2 * DAY + 60), prs: 0, items: 1, built: 'LM-35 full throttle' },
  { id: 'p-odile', name: 'Odile', full_name: 'Odile Kai', role: 'qa', of: 'Kai', from: isoAgo(9 * DAY), to: isoAgo(3 * DAY), prs: 0, items: 1, built: 'BEA-833 sessions end everywhere' },
  { id: 'p-sable', name: 'Sable', full_name: 'Sable Codex', role: 'session', of: 'Codex', from: isoAgo(52 * DAY), to: isoAgo(3 * DAY + 200), prs: 3, items: 3, built: '48 items done · 3 PRs merged' },
];

/** A plaque's record, its lists as long as the plaque's counts. */
export function fixturePlaque(id: string): PlaqueDetail | undefined {
  const p = PLAQUES.find((x) => x.id === id);
  if (!p) return undefined;
  const work = p.built.split(' ')[0];
  const what = p.built.split(' · ')[0].replace(`${work} `, '');
  return {
    ...p,
    runs: [{ id: `run-${p.name.toLowerCase()}`, work, started: p.from, ended: p.to, outcome: 'done' }],
    merged: Array.from({ length: p.prs }, (_, i) => ({ url: `https://github.com/acme/app/pull/${88 + i}`, title: i ? `Follow-up ${i} for ${work}` : what, at: p.to })),
    done: Array.from({ length: p.items }, (_, i) => ({ id: i ? `${work}-${i}` : work, title: what, at: p.to })),
    letters: [],
  };
}

/** Each session's open questions, as many as its raised hand counts: Kai 7, Shiro 2, Haru 1. */
const NEEDS: NeedRow[] = [
  { id: 'D-12', kind: 'decision', what: 'Add weftco/weft-cli to the synced repos?', unblocks: 'Kai on BEA-939', state: 'ready', opened_at: isoAgo(32),
    actions: [{ label: 'Yes', op: 'decision.answer', args: { id: 'D-12', answer: 'yes' } }, { label: 'No', op: 'decision.answer', args: { id: 'D-12', answer: 'no' } }] },
  { id: 'D-14', kind: 'gate', what: 'Release BEA-939 to prod', unblocks: 'the Beacon release', state: 'ready', opened_at: isoAgo(70),
    actions: [{ label: 'Approve', op: 'decision.answer', args: { id: 'D-14', answer: 'Approve' }, touch_id: true }, { label: 'Reject', op: 'decision.answer', args: { id: 'D-14', answer: 'Reject' } }] },
  { id: 'D-15', kind: 'decision', what: 'Which alarm threshold for BEA-974: 5 or 10 minutes?', unblocks: 'Fenn on BEA-974', state: 'ready', opened_at: isoAgo(44),
    actions: [{ label: '5 minutes', op: 'decision.answer', args: { id: 'D-15', answer: '5 minutes' } }, { label: '10 minutes', op: 'decision.answer', args: { id: 'D-15', answer: '10 minutes' } }] },
  { id: 'D-16', kind: 'command', what: 'Run `gh auth refresh -s workflow` on your machine', unblocks: 'Kai pushing workflow files', state: 'ready', opened_at: isoAgo(58),
    actions: [{ label: 'Done', op: 'decision.answer', args: { id: 'D-16', answer: 'Done' } }, { label: 'Not now', op: 'decision.answer', args: { id: 'D-16', answer: 'Not now' } }] },
  { id: 'D-17', kind: 'decision', what: 'Plan for BEA-996: 4 items', unblocks: 'Lio on BEA-996', state: 'ready', opened_at: isoAgo(21), plan: true,
    actions: [{ label: 'Approve', op: 'decision.answer', args: { id: 'D-17', answer: 'Approve' } }, { label: 'Change it', op: 'decision.answer', args: { id: 'D-17', answer: 'Change it' } }] },
  { id: 'D-18', kind: 'task', what: 'Send the load-test notice to the QA channel', unblocks: 'the first load test', state: 'ready', opened_at: isoAgo(95), actions: [] },
  { id: 'D-19', kind: 'decision', what: 'Retry the flaky checkout test once?', unblocks: 'Dara reviewing BEA-939', state: 'on_hold', opened_at: isoAgo(130),
    actions: [{ label: 'Off hold', op: 'needs_you.hold', args: { subject: 'D-19' } }] },
  { id: 'D-20', kind: 'decision', what: 'Ship the alarm digest today?', unblocks: 'Shiro on BEA-943', state: 'ready', opened_at: isoAgo(36),
    actions: [{ label: 'Yes', op: 'decision.answer', args: { id: 'D-20', answer: 'yes' } }, { label: 'No', op: 'decision.answer', args: { id: 'D-20', answer: 'no' } }] },
  { id: 'D-21', kind: 'look', what: 'Look at the new alarm page before it merges', unblocks: 'Shiro on BEA-943', state: 'ready', opened_at: isoAgo(40), actions: [] },
  { id: 'D-22', kind: 'decision', what: 'Allow a seventh builder for LM-28?', unblocks: 'Haru on LM-12', state: 'ready', opened_at: isoAgo(26),
    actions: [{ label: 'Yes', op: 'decision.answer', args: { id: 'D-22', answer: 'yes' } }, { label: 'No', op: 'decision.answer', args: { id: 'D-22', answer: 'no' } }] },
];

/** Needs you as `needs_you.get` answers it for the small town: the same count the town shows. */
export function fixtureNeeds(): NeedsYou {
  return { rows: structuredClone(NEEDS), count: NEEDS.length };
}

const GIVEN = ['Ada', 'Bo', 'Cyra', 'Dov', 'Eli', 'Faye', 'Gus', 'Hana', 'Ivo', 'Jia', 'Kip', 'Lena', 'Milo', 'Nell', 'Oz', 'Pema', 'Quin', 'Rhea', 'Sami', 'Tali', 'Uma', 'Vik', 'Wynn', 'Xia', 'Yara', 'Zev'];
const ROLES = ['builder', 'builder', 'reviewer', 'research', 'designer', 'qa'];
const STATUSES: ResidentStatus[] = ['busy', 'busy', 'busy', 'idle', 'waiting', 'resting'];
const PROJECTS = [['Loom', '#4A80DD'], ['Beacon', '#E15D6A'], ['Weft', '#8C67D6'], ['QuickerDomain', '#2FA7A0'], ['ColumnarDB', '#C9A13B'], ['Atlas', '#5FAE4E'], ['Harbor', '#C25AA0'], ['Quill', '#5468C9']];

/** A town of `n` residents: 8 districts of 4 homes, each home with up to 8 helpers. */
export function bigTown(n = 200): TownSnapshot {
  const districts: DistrictView[] = PROJECTS.map(([name, hue], i) => {
    const north = i < 4;
    const col = i % 4;
    return { id: name.toLowerCase(), name, hue, x: [-96, -48, 48, 96][col], z: north ? -14 : 16, pinned: false, lots: 4, shipped: 4 + ((i * 7) % 29), review: 1 + (i % 4), landed: i % 3 };
  });
  const residents: ResidentView[] = [];
  let k = 0;
  const homes = districts.length * 4;
  const helpers = Math.max(0, n - homes);
  for (let h = 0; h < homes && residents.length < n; h++) {
    const perHome = Math.min(8, Math.floor(helpers / homes) + (h < helpers % homes ? 1 : 0));
    const d = districts[h % districts.length];
    const lot = Math.floor(h / districts.length);
    const name = `${GIVEN[h % GIVEN.length]}${h >= GIVEN.length ? ' ' + String.fromCharCode(65 + Math.floor(h / GIVEN.length)) + '.' : ''}`;
    const id = `s-${h}`;
    const status = STATUSES[h % STATUSES.length];
    residents.push({ id, kind: 'session', name, full_name: name, handle: name, runtime: h % 5 === 0 ? 'codex' : 'claude', district: d.id, lot: lotAt(d, lot), status, action: 'editing a file', work: `${d.name.slice(0, 3).toUpperCase()}-${100 + h}`,
      needs_you: h % 7 === 0 ? 1 + (h % 3) : undefined, look_seed: hashOf(id) });
    for (let s = 0; s < perHome; s++, k++) {
      const given = `${GIVEN[(k * 5) % GIVEN.length]} ${String.fromCharCode(65 + (k % 26))}.`;
      residents.push({ id: `${id}/h${s}`, kind: 'helper', name: given, full_name: given, handle: `${name}/h${s}`, role: ROLES[k % ROLES.length], parent: id, district: d.id, seat: s,
        status: STATUSES[(k * 3) % STATUSES.length], action: 'running tests', work: `${d.name.slice(0, 3).toUpperCase()}-${200 + k}`, look_seed: hashOf(`${id}/${s}`) });
    }
  }
  const sessions = residents.filter((r) => r.kind === 'session').length;
  return {
    cursor: { epoch: 'fixture-big', seq: 1, tick: 1, v: 1 },
    summary: { homes: sessions, helpers: residents.length - sessions, need_you: residents.reduce((a, r) => a + (r.needs_you ?? 0), 0), letters: 0, laws: 1, plaques: 0, yard: 0, disk_free_gb: 18, light: 'day' },
    districts,
    residents,
    blocks: [],
    letters: [],
    hall: hall(fixtureLaws()),
    yard: [],
    plaques: [],
  };
}

/** A town shaped like a real owner's on a busy day: 12 homes and 55 helpers over 9 repos, four of them with nobody
 *  home, one repo with 22 shipped and 9 in review, and 11 questions open (6 Kai, 3 Shiro, 2 Haru). */
export function ownerTown(): TownSnapshot {
  const repos: [id: string, name: string, hue: string, shipped: number, review: number, lastMins: number, by: string][] = [
    ['pki-infra', 'pki-infra', '#4A80DD', 22, 9, 3, 'Kai'],
    ['loom', 'loom', '#8C67D6', 31, 4, 1, 'Haru'],
    ['pki-app', 'pki-app', '#E15D6A', 8, 3, 12, 'Shiro'],
    ['pki-agent', 'pki-agent', '#2FA7A0', 5, 2, 40, 'Kaze'],
    ['columnardb', 'columnardb', '#C9A13B', 3, 1, 90, 'Ren'],
    ['domains', 'domains', '#5FAE4E', 2, 1, 2 * DAY + 200, 'Kai'],
    ['landing', 'landing', '#C25AA0', 4, 0, 5 * DAY, 'Shiro'],
    ['notifier', 'notifier', '#5468C9', 1, 0, 9 * DAY, 'Kaze'],
    ['engineering', 'engineering', '#7A8A9A', 0, 0, 21 * DAY, 'Haru'],
  ];
  const districts: DistrictView[] = repos.map(([id, name, hue, shipped, review, lastMins, by], i) => ({
    id, name, hue, x: (i - 4) * 30, z: 0, pinned: false, lots: 0, shipped, review, landed: i < 2 ? 2 : 0,
    items: [
      ...Array.from({ length: Math.min(review, 12) }, (_, k) => ({ id: `${id.slice(0, 3).toUpperCase()}-${900 + k}`, title: REVIEW_TITLES[(i + k) % REVIEW_TITLES.length], state: 'review' as const, at: isoAgo(30 + k * 70) })),
      ...Array.from({ length: Math.min(shipped, 12) }, (_, k) => ({ id: `${id.slice(0, 3).toUpperCase()}-${800 + k}`, title: SHIPPED_TITLES[(i * 3 + k) % SHIPPED_TITLES.length], state: 'shipped' as const, at: isoAgo(200 + k * 900) })),
    ],
    last: { at: isoAgo(lastMins), item: `${id.slice(0, 3).toUpperCase()}-900`, by },
  }));
  type S = { name: string; district: string; status: ResidentStatus; needs: number; helpers: number; action: string; block?: string };
  const sessions: S[] = [
    { name: 'Kai', district: 'pki-infra', status: 'busy', needs: 6, helpers: 9, action: 'reading the terraform plan for PKI-412' },
    { name: 'Shiro', district: 'pki-app', status: 'busy', needs: 3, helpers: 6, action: 'editing issuer.ts for PKI-377' },
    { name: 'Haru', district: 'loom', status: 'busy', needs: 2, helpers: 12, action: 'reviewing the town PR' },
    { name: 'Kaze', district: 'pki-agent', status: 'busy', needs: 0, helpers: 5, action: 'running the agent tests' },
    { name: 'Ren', district: 'columnardb', status: 'idle', needs: 0, helpers: 2, action: 'read the bench results' },
    { name: 'Sora', district: 'pki-infra', status: 'busy', needs: 0, helpers: 4, action: 'applying the staging plan' },
    { name: 'Mika', district: 'pki-infra', status: 'waiting', needs: 0, helpers: 3, action: 'waiting for CI on PKI-420' },
    { name: 'Tomo', district: 'pki-infra', status: 'idle', needs: 0, helpers: 0, action: 'done with PKI-401' },
    { name: 'Yori', district: 'loom', status: 'busy', needs: 0, helpers: 6, action: 'editing stage.ts' },
    { name: 'Nao', district: 'loom', status: 'resting', needs: 0, helpers: 2, action: 'finished the sync fix' },
    { name: 'Aki', district: 'pki-app', status: 'busy', needs: 0, helpers: 4, action: 'running the e2e suite' },
    { name: 'Hiro', district: 'pki-agent', status: 'dark', needs: 0, helpers: 2, action: 'running tests' },
  ];
  const statuses: ResidentStatus[] = ['busy', 'busy', 'idle', 'busy', 'waiting', 'busy', 'idle'];
  const residents: ResidentView[] = [];
  const perLot = new Map<string, number>();
  let k = 0;
  for (const s of sessions) {
    const d = districts.find((x) => x.id === s.district)!;
    const lot = perLot.get(d.id) ?? 0;
    perLot.set(d.id, lot + 1);
    const id = `s-${s.name.toLowerCase()}`;
    residents.push({ id, kind: 'session', name: s.name, full_name: s.name, handle: s.name, runtime: 'claude', district: d.id, lot: { x: d.x + lot * LOT_W, z: d.z, pinned: false }, status: s.status, action: s.action,
      action_at: minsAgo(1 + (hashOf(id) % 9)), work: `${d.id.slice(0, 3).toUpperCase()}-${400 + lot}`, needs_you: s.needs || undefined, look_seed: hashOf(id) });
    for (let h = 0; h < s.helpers; h++, k++) {
      const given = GIVEN[(k * 7) % GIVEN.length];
      residents.push({ id: `${id}/${given.toLowerCase()}${h}`, kind: 'helper', name: given, full_name: `${given} ${s.name}`, handle: `${s.name}/${ROLES[k % ROLES.length]}-${h + 1}`, role: ROLES[k % ROLES.length], runtime: 'claude', parent: id,
        district: d.id, seat: h, status: statuses[k % statuses.length], action: 'running tests', action_at: minsAgo(k % 6), work: `${d.id.slice(0, 3).toUpperCase()}-${500 + k}`, look_seed: hashOf(`${id}/${h}`) });
    }
  }
  for (const d of districts) d.lots = perLot.get(d.id) ?? 0;
  const homes = residents.filter((r) => r.kind === 'session').length;
  return {
    cursor: { epoch: 'fixture-owner', seq: 1, tick: 1, v: 1 },
    summary: { homes, helpers: residents.length - homes, need_you: OWNER_NEEDS.length, letters: 0, laws: 1, plaques: 0, yard: 0, disk_free_gb: 6, light: 'day' },
    districts,
    residents,
    blocks: [],
    letters: [],
    hall: hall(fixtureLaws()),
    yard: [],
    plaques: [],
  };
}

const REVIEW_TITLES = ['Rotate the intermediate CA', 'Issuer health endpoint', 'Split the renewal worker', 'Retry ACME orders on 429', 'Audit log export', 'Terraform state locking', 'Agent heartbeat backoff'];
const SHIPPED_TITLES = ['OCSP stapling', 'CRL cache', 'Key escrow alarms', 'Staging plan diff', 'Cert inventory page', 'Renewal dashboard', 'DNS-01 solver', 'Billing webhooks', 'Agent self-update', 'Fleet tags', 'SSO login', 'Bulk revoke'];

/** The owner town's 11 open questions: 6 from Kai, 3 from Shiro, 2 from Haru. */
const OWNER_NEEDS: NeedRow[] = [
  ...['Apply the staging plan for PKI-412?', 'Raise the issuer rate limit to 50/s?', 'Which region for the new HSM?', 'Merge PKI-405 on local proof?', 'Drop the legacy CRL path?', 'Ship PKI-420 to QA today?'].map(
    (what, i): NeedRow => ({ id: `D-${30 + i}`, kind: 'decision', what, unblocks: 'Kai on PKI-412', state: 'ready', opened_at: isoAgo(10 + i * 17),
      actions: [{ label: 'Yes', op: 'decision.answer', args: { id: `D-${30 + i}`, answer: 'yes' } }, { label: 'No', op: 'decision.answer', args: { id: `D-${30 + i}`, answer: 'no' } }] })),
  ...['Keep the old issuer UI behind a flag?', 'Use the new colour for expired certs?', 'Release PKI-377 to prod'].map(
    (what, i): NeedRow => ({ id: `D-${40 + i}`, kind: i === 2 ? 'gate' : 'decision', what, unblocks: 'Shiro on PKI-377', state: 'ready', opened_at: isoAgo(25 + i * 30),
      actions: [{ label: i === 2 ? 'Approve' : 'Yes', op: 'decision.answer', args: { id: `D-${40 + i}`, answer: i === 2 ? 'Approve' : 'yes' }, touch_id: i === 2 }, { label: i === 2 ? 'Reject' : 'No', op: 'decision.answer', args: { id: `D-${40 + i}`, answer: i === 2 ? 'Reject' : 'no' } }] })),
  ...['Allow a 13th builder?', 'Plan for the town play: 5 items'].map(
    (what, i): NeedRow => ({ id: `D-${50 + i}`, kind: 'decision', what, unblocks: 'Haru on the town', state: 'ready', opened_at: isoAgo(5 + i * 12), plan: i === 1 || undefined,
      actions: [{ label: i ? 'Approve' : 'Yes', op: 'decision.answer', args: { id: `D-${50 + i}`, answer: i ? 'Approve' : 'yes' } }, { label: i ? 'Change it' : 'No', op: 'decision.answer', args: { id: `D-${50 + i}`, answer: i ? 'Change it' : 'no' } }] })),
];

/** Needs you for the owner town. */
export function ownerNeeds(): NeedsYou {
  return { rows: structuredClone(OWNER_NEEDS), count: OWNER_NEEDS.length };
}

export function townNamed(name: string): TownSnapshot {
  return name === 'big' ? bigTown(200) : name === 'owner' ? ownerTown() : smallTown();
}
