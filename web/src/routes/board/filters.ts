import type { Priority, Stage, WorkCard, WorkState } from '../../lib/types';
import type { Grouping } from '../../lib/views.svelte';
import { clock } from '../../lib/clock.svelte';

export type Quick = 'needs' | 'running' | 'lost' | 'blocked' | 'risk' | 'look' | 'quiet';
/** Home's "N items quiet 3+ days" opens the board on these (CER-645): unfinished, no fact for three days. */
const QUIET_MS = 3 * 86_400_000;
const LIVE = ['running', 'validating', 'awaiting_owner', 'stalled'] as const;

export const QUICK: Record<Quick, { label: string; test: (c: WorkCard) => boolean }> = {
  needs: { label: 'Needs you', test: (c) => c.decisions_open > 0 || c.gates_open > 0 },
  running: { label: 'Agents running', test: (c) => LIVE.some((s) => (c.exec_summary.counts[s] ?? 0) > 0) },
  lost: { label: 'Lost agents', test: (c) => (c.exec_summary.counts.lost ?? 0) + (c.exec_summary.counts.interrupted ?? 0) > 0 },
  blocked: { label: 'Blocked', test: (c) => c.blocked },
  risk: { label: 'High risk', test: (c) => c.risk === 'high' || c.risk === 'critical' },
  look: { label: 'Needs a look', test: (c) => !!c.frozen || !!c.unverified },
  quiet: {
    label: 'Quiet 3+ days',
    test: (c) => c.state !== 'done' && c.state !== 'cancelled' && (!c.last_fact || clock.now - Date.parse(c.last_fact.at) >= QUIET_MS),
  },
};

export interface Filters {
  q: string;
  repo: string;
  person: string;
  session: string;
  label: string;
  quick: string;
}

export function matcher(f: Filters): (c: WorkCard) => boolean {
  const q = f.q.trim().toLowerCase();
  const quick = QUICK[f.quick as Quick]?.test ?? (() => true);
  return (c) =>
    quick(c) &&
    (!f.repo || c.repo === f.repo) &&
    (!f.person || (f.person === '-' ? !c.accountable_id : c.accountable_id === f.person)) &&
    (!f.session || c.owner?.session_id === f.session) &&
    (!f.label || c.areas.includes(f.label)) &&
    (!q || [c.id, c.title, c.repo ?? '', c.accountable_id ?? '', ...c.areas].some((s) => s.toLowerCase().includes(q)));
}

/** The board's columns follow the derived stages. Waiting on QA (merged, on QA) and finished (QA verified, in
 *  prod) share a column each, so the board fits a laptop; every card there says its own stage. A drop moves the
 *  card to the state its column reads as. */
export type ColumnKey = 'planned' | 'building' | 'in_pr' | 'qa' | 'shipped';
export const COLUMNS: { key: ColumnKey; label: string; stages: Stage[]; state: WorkState; empty: string }[] = [
  { key: 'planned', label: 'Planned', stages: ['planned'], state: 'todo', empty: 'Nothing planned on now' },
  { key: 'building', label: 'Building', stages: ['building'], state: 'in_progress', empty: 'Nothing being built' },
  { key: 'in_pr', label: 'In PR', stages: ['in_pr'], state: 'in_review', empty: 'No open PRs' },
  { key: 'qa', label: 'Merged → QA', stages: ['merged', 'on_qa'], state: 'in_review', empty: 'Nothing waiting on QA' },
  { key: 'shipped', label: 'Verified → prod', stages: ['qa_verified', 'in_prod'], state: 'done', empty: 'Nothing finished lately' },
];

const COLUMN_OF = Object.fromEntries(COLUMNS.flatMap((c) => c.stages.map((s) => [s, c.key]))) as Record<Stage, ColumnKey>;
export const columnOf = (c: WorkCard): ColumnKey => COLUMN_OF[c.stage] ?? 'planned';

const PRIORITY_ORDER: Priority[] = ['urgent', 'high', 'medium', 'low', 'none'];
const PRIORITY_WORD: Record<Priority, string> = { urgent: 'Urgent', high: 'High', medium: 'Medium', low: 'Low', none: 'No priority' };

/** A card's swimlane under a grouping: its key (for order) and its heading. */
export function laneOf(c: WorkCard, g: Grouping): { key: string; label: string } {
  switch (g) {
    case 'repo':
      return { key: c.repo ?? '~', label: c.repo ?? 'No repo' };
    case 'person':
      return { key: c.accountable_id ?? '~', label: c.accountable_id ?? 'unassigned' };
    case 'session':
      return c.owner
        ? { key: c.owner.session_id, label: c.owner.session_name ?? `session ${c.owner.session_id.slice(0, 8)}` }
        : { key: '~', label: 'No session' };
    case 'priority':
      return { key: String(PRIORITY_ORDER.indexOf(c.priority)), label: PRIORITY_WORD[c.priority] };
    default:
      return { key: '', label: '' };
  }
}

export const GROUP_WORD: Record<Grouping, string> = {
  none: 'No grouping',
  repo: 'Repo',
  person: 'Person',
  session: 'Session',
  priority: 'Priority',
  state: 'Status',
};
