// The town's hour: the app passes the local hour at load and once a minute after. Night falls after dusk and lifts
// at dawn unless the owner flipped Night themselves; the top bar's weather mark follows what the sky shows.

/** Dusk and dawn, in hours. */
export const DUSK = 19.75;
export const DAWN = 6;

export const isNightHour = (hour: number) => hour >= DUSK || hour < DAWN;

/** The light's phases through a day: the town relights only when the hour crosses into another one. */
export type LightPhase = 'dawn' | 'day' | 'golden' | 'dusk' | 'night';

/** Where the sun is gold (low) or high, as the light reads it: gold until 8:30, high until 17:00, gold to 18:30. */
export function phaseOf(hour: number): LightPhase {
  const h = ((hour % 24) + 24) % 24;
  if (isNightHour(h)) return 'night';
  if (h < 8.5) return 'dawn';
  if (h < 17) return 'day';
  return h < 18.5 ? 'golden' : 'dusk';
}

/** The top bar's clock from the device ("Thu 24 Dec · 10:30"), in the owner's locale. */
export function clockLine(d: Date, locale?: string): string {
  const day = d.toLocaleDateString(locale, { weekday: 'short', day: 'numeric', month: 'short' }).replace(',', '');
  return `${day} · ${d.toLocaleTimeString(locale, { hour: 'numeric', minute: '2-digit' })}`;
}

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
