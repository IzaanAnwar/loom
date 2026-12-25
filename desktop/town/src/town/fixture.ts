// Fixed towns for the test page and the screenshots, in loom's own shapes: the designer's town of 24 Dec (6
// homes, 12 helpers) and a generated big town (200 residents). The app never uses these.
import type { BlockView, DistrictView, HallView, ResidentStatus, ResidentView, TownSnapshot } from './types';

export const LOT_W = 10.5;

/** The fixed day the fixtures describe, Thu 24 Dec at 10:30 local time, in epoch seconds. */
export const FIXTURE_AT = new Date(2026, 11, 24, 10, 30).getTime() / 1000;
const minsAgo = (m: number) => FIXTURE_AT - m * 60;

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
  { name: 'Kaze', district: 'weft', lot: 0, runtime: 'claude', status: 'waiting', action: 'waiting for CI on WF-20', work: 'WF-20', needs: 0, letters: 5, block: 'ci', helpers: [] },
  { name: 'Sora', district: 'qd', lot: 0, runtime: 'codex', status: 'busy', action: 'editing checkout.ts for QK-14', work: 'QK-14', needs: 0, helpers: [['Ilse', 'qa', 'QK-14', 'busy', 'running the checkout test']] },
  { name: 'Ren', district: 'cdb', lot: 0, runtime: 'claude', status: 'dark', action: 'running tests for CD-41', work: 'CD-41', needs: 0, helpers: [] },
];

const BLOCKS: BlockView[] = [
  { id: 'slot', kind: 'slot', title: '6 of 6 builder slots · LM-28 waits', stops: ['s-haru'], since: '08:46', root: 'slot', severity: 'slows', blast: { residents: 1, stopped: 1, since: minsAgo(26) }, district: 'loom', facts: [],
    clears: [{ label: 'Queue', op: 'capacity.set', args: { pool: 'builders', n: 7 }, act: 'ordinary', proof: false, who: 'owner', effect: 'LM-28 starts now' }] },
  { id: 'ci', kind: 'ci', title: "Weft's CI stopped: billing limit", stops: ['s-kaze'], since: '06:20', root: 'ci', severity: 'stops', blast: { residents: 1, stopped: 1, since: minsAgo(232) }, district: 'weft', facts: [],
    clears: [{ label: 'Open GitHub billing', op: 'open.url', args: { url: 'https://github.com/settings/billing' }, act: 'ordinary', proof: false, who: 'owner' }] },
  { id: 'ask:D-12', kind: 'ask', title: 'D-12 waits on you: add weftco/weft-cli to the synced repos', stops: ['s-kai'], holder: 'owner', since: '09:58', root: 'ask:D-12', severity: 'stops', blast: { residents: 1, stopped: 1, since: minsAgo(32) }, facts: [],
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

/** The hall with `laws` standing laws, as loom sends it. */
function hall(laws: number): HallView {
  return {
    laws: Array.from({ length: laws }, (_, i) => ({ id: `L-${i + 1}`, kind: 'config:gh.repos', label: 'Add a repo line to the config', made_at: '20 Dec', uses: i })),
    throttle: { on: false },
    builders: { live: 4, limit: 6, queued: 1 },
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
    summary: { homes: 6, helpers: 12, need_you: 10, letters: 5, laws: 4, plaques: 6, yard: 2, disk_free_gb: 41, light: 'day',
      everyone: { from: 'Kai', text: 'QA is reserved today from 10:45 to 11:45 UTC for the first load test.', at: '08:41' } },
    districts: DISTRICTS.map((d) => ({ ...d })),
    residents: residentsOf(SESSIONS, DISTRICTS),
    blocks: BLOCKS.map((b) => ({ ...b })),
    letters: [],
    hall: hall(4),
    yard: [
      { id: 'Y-3', repo: 'loom', branch: 'yard/juno/sky-shader-lut', by: 'Juno', opened_at: '23 Dec 21:10', expires_at: '26 Dec 21:10', state: 'open' },
      { id: 'Y-2', repo: 'weft', branch: 'yard/dara/faster-diff', by: 'Dara', opened_at: '22 Dec 14:02', expires_at: '25 Dec 14:02', state: 'promoted', work: 'WF-24' },
    ],
    plaques: [
      { id: 'p-ash', name: 'Ash', full_name: 'Ash Haru', role: 'builder', of: 'Haru', from: '19 Dec', to: '22 Dec', prs: 0, items: 0, built: 'LM-19 disk floors' },
      { id: 'p-mira', name: 'Mira', full_name: 'Mira Haru', role: 'reviewer', of: 'Haru', from: '20 Dec', to: '23 Dec', prs: 0, items: 0, built: '14 reviews, 6 bugs caught' },
      { id: 'p-nico', name: 'Nico', full_name: 'Nico Haru', role: 'builder', of: 'Haru', from: '22 Dec', to: '23 Dec', prs: 0, items: 0, built: 'the round-4 office prototype' },
      { id: 'p-elm', name: 'Elm', full_name: 'Elm Haru', role: 'research', of: 'Haru', from: '21 Dec', to: '22 Dec', prs: 0, items: 0, built: 'LM-35 full throttle' },
      { id: 'p-odile', name: 'Odile', full_name: 'Odile Kai', role: 'qa', of: 'Kai', from: '15 Dec', to: '21 Dec', prs: 0, items: 0, built: 'BEA-833 sessions end everywhere' },
      { id: 'p-sable', name: 'Sable', full_name: 'Sable Codex', role: 'session', of: 'Codex', from: '2 Nov', to: '21 Dec', prs: 0, items: 0, built: '48 items done' },
    ],
  };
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
    summary: { homes: sessions, helpers: residents.length - sessions, need_you: residents.reduce((a, r) => a + (r.needs_you ?? 0), 0), letters: 0, laws: 4, plaques: 12, yard: 3, disk_free_gb: 18, light: 'day' },
    districts,
    residents,
    blocks: [],
    letters: [],
    hall: hall(4),
    yard: [],
    plaques: [],
  };
}

export function townNamed(name: string): TownSnapshot {
  return name === 'big' ? bigTown(200) : smallTown();
}
