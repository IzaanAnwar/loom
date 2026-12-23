/**
 * LOOM-574: the arithmetic every inline SVG chart shares: linear scales, clean ticks, compact numbers and short
 * dates. Kept free of Svelte so it is unit-testable and the charts stay small.
 */

export type Scale = ((v: number) => number) & { domain: [number, number]; range: [number, number] };

/** A linear map from `domain` to `range`; a zero-width domain maps everything to the range's start. */
export function linear(domain: [number, number], range: [number, number]): Scale {
  const [d0, d1] = domain;
  const [r0, r1] = range;
  const span = d1 - d0;
  const f = ((v: number) => (span === 0 ? r0 : r0 + ((v - d0) / span) * (r1 - r0))) as Scale;
  f.domain = domain;
  f.range = range;
  return f;
}

/** About `count` round ticks from 0 (or `min`) to at least `max`: 1, 2 or 5 times a power of ten apart. */
export function ticks(max: number, count = 4, min = 0, integer = false): number[] {
  if (!(max > min)) return [min];
  const raw = (max - min) / count;
  const pow = 10 ** Math.floor(Math.log10(raw));
  let step = [1, 2, 5, 10].map((m) => m * pow).find((s) => s >= raw) ?? raw;
  if (integer) step = Math.max(1, Math.round(step));
  const out: number[] = [];
  for (let v = Math.floor(min / step) * step; v < max + step * 0.999; v += step) out.push(Number(v.toFixed(10)));
  return out;
}

/** In full under 10,000 (1,234), compact above (12K, 1.2M). */
export function compact(n: number): string {
  const a = Math.abs(n);
  if (a < 10_000) return Math.round(n).toLocaleString('en-US');
  if (a < 1_000_000) return `${Math.round(n / 1000)}K`;
  return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** "27 Nov" from an ISO time (UTC, as the server writes it); "7 Mar 2028" outside the current year. */
export function shortDay(iso: string, withYear = false): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const year = withYear || d.getUTCFullYear() !== new Date().getUTCFullYear() ? ` ${d.getUTCFullYear()}` : '';
  return `${d.getUTCDate()} ${MONTHS[d.getUTCMonth()]}${year}`;
}

/** Ticks on UTC day boundaries (week boundaries past two weeks) between t0 and t1 (ms), at most `max` of them. */
export function dayTicks(t0: number, t1: number, max: number): number[] {
  const DAY = 86_400_000;
  const span = t1 - t0;
  const step = span > 14 * DAY ? 7 * DAY : DAY;
  let every = step;
  while (span / every > Math.max(1, max)) every += step;
  const out: number[] = [];
  for (let t = Math.ceil(t0 / step) * step; t <= t1; t += every) out.push(t);
  return out;
}

/** Hours as the most readable unit: "45 min", "6 h", "3.5 d". */
export function duration(hours: number): string {
  if (hours <= 0) return '0';
  if (hours < 1) return `${Math.max(1, Math.round(hours * 60))} min`;
  if (hours < 24) return `${Math.round(hours)} h`;
  const d = hours / 24;
  return `${d < 10 ? d.toFixed(1).replace(/\.0$/, '') : Math.round(d)} d`;
}

/** Round ticks for a duration axis in hours: whole hours up to about a day, whole days past that. */
export function durationTicks(maxHours: number, count = 4): number[] {
  return maxHours <= 30 ? ticks(maxHours, count) : ticks(maxHours / 24, count).map((d) => d * 24);
}

/** The value at quantile `q` (0..1) of `values`, nearest rank; null for none. */
export function quantile(values: number[], q: number): number | null {
  if (values.length === 0) return null;
  const s = [...values].sort((a, b) => a - b);
  const i = Math.min(s.length - 1, Math.max(0, Math.ceil(s.length * q) - 1));
  return s[i];
}

/** The categorical series colors, in fixed order (validated for both themes in tokens.css): never cycled. */
export const SERIES = ['var(--series-1)', 'var(--series-2)', 'var(--series-3)'] as const;
