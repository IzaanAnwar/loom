import type { Stat, Unit } from './types';

export function duration(s: number): string {
  if (s < 60) return `${Math.round(s)}s`;
  if (s < 3600) return `${Math.round(s / 60)}m`;
  if (s < 86_400) return `${trim(s / 3600)}h`;
  return `${trim(s / 86_400)}d`;
}

function trim(x: number): string {
  return x >= 10 ? x.toFixed(0) : x.toFixed(1).replace(/\.0$/, '');
}

export function value(v: number | null, unit: Unit): string {
  if (v === null) return '–';
  switch (unit) {
    case 'seconds':
      return duration(v);
    case 'ratio':
      return `${Math.round(v * 100)}%`;
    case 'tokens':
      return v >= 1e6 ? `${trim(v / 1e6)}M tokens` : v >= 1000 ? `${trim(v / 1000)}k tokens` : `${Math.round(v)} tokens`;
    case 'count':
      return (Math.round(v) || 0).toLocaleString('en-US');
    case 'per_item':
    case 'per_week':
      return v.toFixed(2).replace(/\.?0+$/, '') || '0';
  }
}

const STAT: Record<Stat, string> = {
  median: 'median',
  mean: 'mean',
  count: 'count',
  max: 'max',
  per_week: 'per week',
};

export function statWord(s: Stat): string {
  return STAT[s];
}

export function weekLabel(key: string): string {
  const m = /^\d{4}-W(\d{2})$/.exec(key);
  return m ? `W${Number(m[1])}` : key;
}
