/**
 * Which events can change each of the shared live reads (`live.svelte.ts`), so that a busy stream refetches only
 * what it can change (CER-566). Every tool call, usage sample and lock of every session is an event; at a few per
 * second, refetching the board for each kept the server's readers busy with reads that came back the same.
 *
 * Kept free of imports: `scripts/refetch-rate.mjs` replays a busy stream through these rules.
 */

/** What the board shows: items (stage, proofs, decisions, PRs, pushes), who works on them, releases, capacity and the
 *  sync's health. */
const BOARD_PREFIXES = ['work.', 'pr.', 'decision.', 'evidence.', 'release.', 'deploy.', 'issue.', 'council.', 'capacity.', 'sync.'];

/** Runs and sessions starting, ending or resting change who works on an item. */
const BOARD_KINDS = new Set([
  'run.started',
  'run.ended',
  'run.lost',
  'run.resumed',
  'run.reopened',
  'run.bound',
  'session.started',
  'session.ended',
  'session.rested',
  'session.woke',
  'session.named',
  'install.recorded',
  'train.acked',
  'setting.set',
]);

/** Under a board prefix but shown nowhere on it: a state change always comes with the stage change the card shows. */
const BOARD_NEVER = new Set(['work.state_changed']);

/** True when an event of this kind can change `/api/board`. Tool calls, usage, locks, claims, messages and presence
 *  never do. */
export function changesBoard(kind: string): boolean {
  if (BOARD_NEVER.has(kind)) return false;
  return BOARD_KINDS.has(kind) || BOARD_PREFIXES.some((p) => kind.startsWith(p));
}

/** Bookkeeping: says nothing a person reads on the home page or the agents list. */
const BOOKKEEPING = new Set([
  'run.usage',
  'run.revived',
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
  if (BOOKKEEPING.has(e.type)) return false;
  return !!e.run_id || e.type.startsWith('run.') || e.type.startsWith('session.');
}
