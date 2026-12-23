// LOOM-566: how often the board, home and agents reads are fetched again while sessions are busy. Replays ten minutes
// of a busy event stream (five events a second, mostly tool calls, as `loom bench pages` writes) through the rules
// `live.svelte.ts` uses (`src/lib/refetch.ts`) and its throttles, and prints the reads per minute. The rules before
// LOOM-566 are kept here to show the change; `node scripts/refetch-rate.mjs`.
import { changesAgents, changesBoard, changesHome } from '../src/lib/refetch.ts';

const MINUTES = 10;
const PER_SEC = 5;

/** A busy laptop's hook stream: kind, weight, and whether the event names a run. */
const MIX = [
  ['tool.bash', 55, true],
  ['file.changed', 10, true],
  ['run.usage', 8, true],
  ['test.ran', 4, true],
  ['lock.acquired', 3, true],
  ['lock.released', 3, true],
  ['instructions.loaded', 3, true],
  ['session.process', 2, false],
  ['claim.set', 2, true],
  ['msg.sent', 2, true],
  ['msg.received', 2, false],
  ['job.started', 1, true],
  ['job.ended', 1, true],
  ['skill.invoked', 1, true],
  ['commit.seen', 1, false],
  ['git.commit', 1, true],
  ['git.push', 0.5, true],
  ['work.stage_changed', 0.5, false],
  ['pr.updated', 0.5, false],
  ['evidence.added', 0.3, true],
  ['decision.asked', 0.3, true],
  ['run.started', 0.3, true],
  ['run.ended', 0.3, true],
];

/** Before LOOM-566: everything but these refetched the board, and home and agents re-read once a second. */
const CARD_NEUTRAL = new Set(['tool.bash', 'file.changed', 'run.usage', 'work.state_changed', 'test.ran', 'lock.acquired', 'lock.released', 'claim.set', 'claim.released', 'hold.set', 'hold.released', 'overlap.found', 'msg.received', 'git.commit', 'git.push', 'worktree.added']);
const NOISY = new Set(['tool.bash', 'file.changed', 'test.ran', 'run.usage', 'run.revived', 'work.state_changed', 'lock.acquired', 'lock.released', 'lock.reclaimed', 'claim.set', 'claim.released', 'hold.set', 'hold.released', 'msg.received', 'job.started', 'job.ended', 'session.process', 'instructions.loaded', 'instructions.read', 'skill.invoked', 'pr.updated']);
const BEFORE = {
  board: { every: 500, wants: (e) => !CARD_NEUTRAL.has(e.type) },
  home: { every: 1000, wants: (e) => !NOISY.has(e.type) || e.type === 'tool.bash' },
  agents: { every: 1000, wants: (e) => !!e.run_id || e.type.startsWith('run.') || e.type.startsWith('session.') },
};
const AFTER = {
  board: { every: 500, wants: (e) => changesBoard(e.type) },
  home: { every: 2000, wants: (e) => changesHome(e.type) },
  agents: { every: 2000, wants: (e) => changesAgents(e) },
};

/** A seeded generator, so every run replays the same stream. */
function rng(seed) {
  let s = seed >>> 0;
  return () => ((s = (Math.imul(s, 1664525) + 1013904223) >>> 0) / 2 ** 32);
}

function stream() {
  const next = rng(566);
  const total = MIX.reduce((n, [, w]) => n + w, 0);
  const out = [];
  for (let i = 0; i < MINUTES * 60 * PER_SEC; i++) {
    let pick = next() * total;
    const [type, , run] = MIX.find(([, w]) => (pick -= w) < 0) ?? MIX[0];
    out.push({ at: (i * 1000) / PER_SEC, type, run_id: run ? `run-${i % 7}` : null });
  }
  return out;
}

/** `throttle.ts` in virtual time: a call when idle reads at once, calls within `every` of it read once more at its end. */
function reads(events, rule) {
  let n = 0;
  let busyUntil = -Infinity;
  let pending = false;
  for (const e of events) {
    while (pending && busyUntil <= e.at) {
      n++;
      pending = false;
      busyUntil += rule.every;
    }
    if (!rule.wants(e)) continue;
    if (e.at >= busyUntil) {
      n++;
      busyUntil = e.at + rule.every;
    } else pending = true;
  }
  return n + (pending ? 1 : 0);
}

const events = stream();
const rows = ['board', 'home', 'agents'].map((k) => [k, reads(events, BEFORE[k]) / MINUTES, reads(events, AFTER[k]) / MINUTES]);
console.log(`${events.length} events in ${MINUTES} min (${PER_SEC}/s); reads per minute`);
console.log('read     before  after');
for (const [k, b, a] of rows) console.log(`${k.padEnd(8)} ${b.toFixed(1).padStart(6)} ${a.toFixed(1).padStart(6)}`);
