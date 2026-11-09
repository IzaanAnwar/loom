import { ago, clockTime } from '../../lib/format';
import type { Stop } from '../../lib/types';

const WHY: Record<string, string> = {
  usage_limit: 'Hit the usage limit',
  api_error: 'API error',
  killed: 'Stopped',
  lost: 'Stopped: no reply from it',
  interrupted: 'Stopped: its session ended',
  failed: 'Failed',
  completed: 'Completed',
};

/** Why a run stopped, in words: "Hit the usage limit · resets 15:00", "Lost: no word from it · 20m ago". */
export function stopText(stop: Stop, now: number): string {
  const parts = [WHY[stop.why] ?? stop.why];
  if (stop.resets_at) parts.push(`resets ${clockTime(stop.resets_at).slice(0, 5)}`);
  else if (stop.at) parts.push(`${ago(stop.at, now)} ago`);
  return parts.join(' · ');
}

export function bytes(n: number | null): string {
  if (n === null) return '?';
  const gb = n / 1024 ** 3;
  return gb >= 10 ? `${Math.round(gb)} GB` : `${gb.toFixed(1)} GB`;
}

export { repoName } from '../../lib/repos.svelte';
