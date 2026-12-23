/**
 * Which events can change each of the shared live reads (`live.svelte.ts`), so that a busy stream refetches only
 * what it can change (LOOM-566). Every tool call, usage sample and lock of every session is an event; at a few per
 * second, refetching the board for each kept the server's readers busy with reads that came back the same.
 *
 * Kept free of imports: `scripts/refetch-rate.mjs` replays a busy stream through these rules.
 */

/** Never shown on the board: every session's tool calls, usage, locks, claims, holds, messages, presence and job
 *  bookkeeping, which make up nearly all of a busy stream. Every other kind refetches it, so a kind added later, or
 *  one whose effect on a card or on capacity is indirect (a queued run, a check, a run error), never leaves it
 *  stale. A state change always comes with the stage change the card shows. */
const BOARD_QUIET_PREFIXES = ['tool.', 'lock.', 'claim.', 'hold.', 'msg.', 'instructions.', 'job.'];
const BOARD_QUIET = new Set([
  'run.usage',
  'file.changed',
  'test.ran',
  'skill.invoked',
  'session.process',
  'overlap.found',
  'work.state_changed',
  'git.commit',
  'git.push',
  'worktree.added',
]);

/** True when an event of this kind can change `/api/board`. */
export function changesBoard(kind: string): boolean {
  return !BOARD_QUIET.has(kind) && !BOARD_QUIET_PREFIXES.some((p) => kind.startsWith(p));
}

/** Bookkeeping: says nothing a person reads on the home page or the agents list. */
const BOOKKEEPING = new Set([
  'run.usage',
  'lock.acquired',
  'lock.released',
  'lock.reclaimed',
  'lock.waited',
  'claim.set',
  'claim.released',
  'hold.set',
  'hold.released',
  'instructions.loaded',
  'instructions.read',
  'skill.invoked',
  'session.process',
  'job.started',
  'job.ended',
]);

/** Shown on home only as part of something else that has its own event. */
const HOME_QUIET = new Set(['file.changed', 'test.ran', 'work.state_changed', 'msg.received', 'pr.updated']);

/** Home shows what each session does now (its newest tool call included) and what needs the owner. */
export function changesHome(kind: string): boolean {
  return !BOOKKEEPING.has(kind) && !HOME_QUIET.has(kind);
}

/** The agents list shows each run's state and its newest action. */
export function changesAgents(e: { type: string; run_id?: string | null }): boolean {
  // A job's start and end change the run's row (its running job), though home never shows them (LOOM-566 review).
  if (e.type.startsWith('job.')) return true;
  if (BOOKKEEPING.has(e.type)) return false;
  return !!e.run_id || e.type.startsWith('run.') || e.type.startsWith('session.');
}
