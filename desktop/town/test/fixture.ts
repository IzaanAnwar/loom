// Fixed rooms for the unit tests, the screenshot page and the frame-rate check: six sessions shaped like a real
// day's room, and a twenty-session room. Each is a snapshot in loom's wire shape plus a script in stage seconds.
import type { Played, Player } from '../src/office';
import type { MapMember, Pair, RoomEvent, Snapshot, Spot } from '../src/types';

export const FIXTURE_EPOCH = Date.parse('2026-12-23T11:20:00Z');
const OWNER = 'owner';
const PITCH = 6.6;

/** One scripted event, `t` seconds after the office opens. */
export interface Scripted extends Played {
  t: number;
}

export interface Fixture {
  snapshot: Snapshot;
  script: Scripted[];
  /** The script repeats every `loop` seconds (messages only after the first pass). */
  loop: number;
  /** Random traffic, a few events a second, for the twenty-session load test. */
  load: boolean;
}

/** loom's lot grid: 3×2 up to 4 desks, else ⌈√(1.5n)⌉ columns and rows until at least 2 are free. */
export function spotsFor(n: number): Spot[] {
  let cols = 3,
    rows = 2;
  if (n > 4) {
    cols = Math.ceil(Math.sqrt(1.5 * n));
    rows = Math.ceil(n / cols);
    while (cols * rows < n + 2) rows++;
  }
  const out: Spot[] = [];
  for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) out.push({ x: c * PITCH, z: r * PITCH });
  return out;
}

const at = (minutesAgo: number) => new Date(FIXTURE_EPOCH - minutesAgo * 60_000).toISOString();

interface Seed {
  handle: string;
  status: string;
  minutes: number;
  action: string;
  runtime?: string;
  needs?: number;
  work?: string[];
  helpers?: [string, string, string?][];
}

function members(seeds: Seed[], spots: Spot[], order: number[]): MapMember[] {
  const out: MapMember[] = [];
  seeds.forEach((s, i) => {
    const spot = spots[order[i]];
    const session = `fixture-${s.handle.toLowerCase()}`;
    out.push({
      handle: s.handle,
      session_id: session,
      kind: 'session',
      status: s.status,
      since: at(s.minutes),
      last_seen_at: at(0),
      is_orchestrator: i === 0,
      work: s.work ?? [],
      waiting_on: [],
      owes: [],
      unread: 0,
      claims: 0,
      runtime: s.runtime ?? 'claude',
      action: s.action,
      action_at: at(s.minutes),
      desk: { x: spot.x, z: spot.z, pinned: false },
      near: [],
      needs_you: s.needs || undefined,
    });
    for (const [name, status, item] of s.helpers ?? []) {
      out.push({
        handle: `${s.handle}/${name}`,
        session_id: session,
        parent: s.handle,
        kind: name.replace(/-\d+$/, ''),
        status,
        since: at(5),
        last_seen_at: at(0),
        is_orchestrator: false,
        work: item ? [item] : [],
        waiting_on: [],
        owes: [],
        unread: 0,
        claims: 0,
        action: status === 'busy' ? `working on ${item ?? 'its item'}` : 'waiting',
      });
    }
  });
  // each session hears the others nearest first, as loom orders them
  const sessions = out.filter((m) => !m.parent);
  for (const m of sessions)
    m.near = sessions
      .filter((o) => o !== m)
      .sort((a, b) => Math.hypot(a.desk!.x - m.desk!.x, a.desk!.z - m.desk!.z) - Math.hypot(b.desk!.x - m.desk!.x, b.desk!.z - m.desk!.z))
      .map((o) => o.handle);
  return out;
}

const pair = (a: string, b: string, w: number): Pair => ({ a, b, w, score: -8 * Math.log(1 - w), sources: { requests: 0, messages: 0, items: 0, files: 0, overlaps: 0, repos: 0 } });

/** Six sessions shaped like the real room: Kai with six helpers and questions for the owner, Haru with two. */
export function sixRoom(): Fixture {
  const seeds: Seed[] = [
    {
      handle: 'Kai', status: 'busy', minutes: 15, action: 'reading GitHub for ITEM-939', needs: 11, work: ['ITEM-939'],
      helpers: [['builder-4', 'busy', 'ITEM-939'], ['builder-17', 'busy', 'ITEM-947'], ['builder-18', 'busy', 'ITEM-936'], ['reviewer-2', 'busy', 'ITEM-941'], ['reviewer-3', 'busy', 'ITEM-936'], ['research-5', 'busy', 'ITEM-939']],
    },
    { handle: 'Haru', status: 'idle', minutes: 1, action: 'planning ITEM-925', needs: 1, work: ['ITEM-925'], helpers: [['builder-18', 'busy', 'ITEM-951'], ['reviewer-49', 'busy', 'ITEM-967']] },
    { handle: 'Shiro', status: 'idle', minutes: 1, action: 'talked in the room', needs: 1, work: ['ITEM-943'] },
    { handle: 'Kaze', status: 'idle', minutes: 2, action: 'reading the ITEM-925 plan', work: ['ITEM-868'] },
    { handle: 'Sora', status: 'busy', minutes: 6, action: 'running the Rust tests', runtime: 'codex', helpers: [['designer-1', 'busy', 'ITEM-960']] },
    { handle: 'Ren', status: 'idle', minutes: 45, action: 'waiting for CI' },
  ];
  const spots = spotsFor(seeds.length);
  const snap: Snapshot = {
    me: null,
    members: members(seeds, spots, [4, 5, 3, 2, 1, 7]),
    spots,
    pairs: [pair('Kai', 'Shiro', 0.94), pair('Haru', 'Kai', 0.85), pair('Haru', 'Kaze', 0.43), pair('Haru', 'Shiro', 0.22), pair('Sora', 'Kai', 0.3)],
    seq: 100,
    owner: OWNER,
  };
  const msg = (t: number, who: string, to: string, msg_kind: RoomEvent['msg_kind'], text: string): Scripted => ({ t, event: { kind: 'msg.sent', who, to, msg_kind, text } });
  return {
    snapshot: snap,
    loop: 27,
    load: false,
    script: [
      msg(0.4, 'Kai', 'Shiro', 'request', 'urgent review please, before anything else of ours: dns-infra#136'),
      { t: 2.4, event: { kind: 'run.started', who: 'Kaze/designer-20' } },
      msg(3.3, 'Kai', 'all', 'fyi', 'QA is reserved today from 10:45 to 11:45 UTC for the first load test.'),
      msg(4.2, 'Haru', 'Kai', 'fyi', "thanks, that worked. Two bugs surfaced in loom's batch, so its proof starts at 10:35."),
      { t: 5.6, presence: { handle: 'Kaze', status: 'busy' } },
      msg(6.4, 'Haru', 'Kaze', 'request', 'the owner asks what happened to the idea of the room as an actual office, like a game'),
      { t: 11.4, event: { kind: 'run.ended', who: 'Haru/reviewer-49' } },
      msg(12.0, 'Kaze', 'Haru', 'reply', "it's ITEM-925, 'Room map: sessions in cubicles with subagent seats'."),
      msg(12.4, 'Kai', OWNER, 'request', 'May I delete the old app images from the QA image store? It holds 353 GB.'),
      { t: 14.4, presence: { handle: 'Shiro', status: 'busy' } },
      msg(15.2, 'Kai', 'Haru', 'request', 'how far is ITEM-958 (the owner need not confirm each merge)?'),
      msg(17.2, 'Kai/reviewer-2', 'Kai', 'fyi', 'ITEM-941, early word so the builder can start: infra#389 needs one fix.'),
      msg(20.5, 'Kai', 'Mika', 'request', 'the tunnel works since the new token, both pods run, thank you.'),
    ],
  };
}

function seeded(seed: number) {
  return () => (seed = (seed * 16807) % 2147483647) / 2147483647;
}

const NAMES = ['Kai', 'Haru', 'Shiro', 'Kaze', 'Sora', 'Ren', 'Yuki', 'Mei', 'Taro', 'Nami', 'Kenji', 'Aki', 'Hina', 'Riku', 'Emi', 'Daichi', 'Koa', 'Mio', 'Sota', 'Yua'];
const KINDS = ['builder', 'builder', 'reviewer', 'designer', 'research'];

/** Twenty sessions with 2 to 5 helpers each, and random traffic: the 60 fps test room. */
export function twentyRoom(): Fixture {
  const rnd = seeded(11);
  const seeds: Seed[] = NAMES.map((handle, i) => {
    const busy = rnd() < 0.6;
    const helpers: [string, string, string][] = [];
    const n = 2 + Math.floor(rnd() * 4);
    for (let j = 0; j < n; j++) {
      const kind = KINDS[Math.floor(rnd() * KINDS.length)];
      helpers.push([`${kind}-${j + 1}`, rnd() < 0.8 ? 'busy' : 'idle', `TEST-${100 + i * 10 + j}`]);
    }
    return {
      handle,
      status: busy ? 'busy' : 'idle',
      minutes: busy ? 3 : rnd() < 0.4 ? 50 : 4,
      action: busy ? `reading code for TEST-${100 + i * 10}` : 'waiting for CI',
      runtime: rnd() < 0.3 ? 'codex' : 'claude',
      needs: rnd() < 0.15 ? 1 + Math.floor(rnd() * 3) : 0,
      helpers,
    };
  });
  const spots = spotsFor(seeds.length);
  const pairs: Pair[] = [];
  NAMES.forEach((a, i) => NAMES.forEach((b, j) => j < i && j % 4 === i % 4 && pairs.push(pair(a, b, 0.2 + rnd() * 0.6))));
  return {
    snapshot: { me: null, members: members(seeds, spots, seeds.map((_, i) => i)), spots, pairs, seq: 100, owner: OWNER },
    script: [],
    loop: 0,
    load: true,
  };
}

export function fixtureNamed(name: string | null): Fixture | null {
  return name === 'six' ? sixRoom() : name === 'twenty' ? twentyRoom() : null;
}

/** A random event for the load test: a message between tied sessions, or a session or helper changing state. */
export function loadEvent(snap: Snapshot, rnd: () => number): Scripted {
  const sessions = snap.members.filter((m) => !m.parent);
  const s = sessions[Math.floor(rnd() * sessions.length)];
  const r = rnd();
  if (r < 0.3) {
    const to = s.near?.[Math.floor(rnd() * Math.min(3, s.near.length))];
    if (to) return { t: 0, event: { kind: 'msg.sent', who: s.handle, to, msg_kind: rnd() < 0.4 ? 'request' : 'fyi', text: `test message from ${s.handle}` } };
  }
  return { t: 0, presence: { handle: s.handle, status: rnd() < 0.6 ? 'busy' : 'idle' } };
}

/** The fixture played in stage time: its script (messages repeat every `loop` seconds), and in the load room random
 *  traffic three times a second. */
export function playerOf(f: Fixture): Player {
  let cursor = 0,
    cycle = 0,
    tick = 0;
  const rnd = seeded(5);
  return {
    epoch: FIXTURE_EPOCH,
    take(t, dt) {
      const out: Played[] = [];
      while (f.script.length) {
        const s = f.script[cursor];
        if (!s) {
          if (!f.loop) break;
          cycle++;
          cursor = 0;
          continue;
        }
        if (s.t + cycle * f.loop > t) break;
        cursor++;
        // after the first pass only messages repeat: helpers came and went once
        if (cycle === 0 || s.event?.kind === 'msg.sent') out.push(s);
      }
      if (f.load) {
        tick += dt;
        if (tick >= 1 / 3) {
          tick = 0;
          out.push(loadEvent(f.snapshot, rnd));
        }
      }
      return out;
    },
  };
}
