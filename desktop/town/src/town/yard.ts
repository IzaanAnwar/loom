// The workshop yard's line on its card: loom sends builder-minutes spent and the day's budget; the share is drawn here.
import type { HallView } from './types';

/** "12 of 72 builder-minutes today (17%) · 1 of 1 plot in use · frees from 14:05". */
export function yardLine(y: HallView['yard'], locale?: string): string {
  const pct = y.budget > 0 ? Math.round((y.spent / y.budget) * 100) : 0;
  const parts = [`${y.spent} of ${y.budget} builder-minutes today (${pct}%)`, `${y.used} of ${y.slots} ${y.slots === 1 ? 'plot' : 'plots'} in use`];
  const drop = y.next_drop_at ? new Date(y.next_drop_at) : null;
  if (drop && !Number.isNaN(drop.getTime())) parts.push(`frees from ${drop.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' })}`);
  return parts.join(' · ');
}
