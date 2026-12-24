// The town's hour: the app passes the local hour at load and once a minute after. Night falls after dusk and lifts
// at dawn unless the owner flipped Night themselves; the top bar's weather mark follows what the sky shows.

/** Dusk and dawn, in hours. */
export const DUSK = 19.75;
export const DAWN = 6;

export const isNightHour = (hour: number) => hour >= DUSK || hour < DAWN;

/** The local hour now, as a fraction. */
export const hourNow = (d = new Date()) => d.getHours() + d.getMinutes() / 60;

/** The hour in a page address (`hour=21.5`), else now. */
export function hourOf(q: URLSearchParams, now = hourNow()): number {
  const v = Number(q.get('hour'));
  return q.has('hour') && Number.isFinite(v) && v >= 0 && v < 24 ? v : now;
}

export type Sky = 'sun' | 'sunset' | 'moon' | 'cloud' | 'storm';

/** The weather mark: trouble first (a storm, a CI cloud), then the moon at night, the low sun near dusk. */
export function skyMark({ storm, clouds, night, hour }: { storm: boolean; clouds: number; night: boolean; hour: number }): Sky {
  if (storm) return 'storm';
  if (clouds) return 'cloud';
  if (night || isNightHour(hour)) return 'moon';
  return hour >= DUSK - 1.5 || hour < DAWN + 1.25 ? 'sunset' : 'sun';
}
