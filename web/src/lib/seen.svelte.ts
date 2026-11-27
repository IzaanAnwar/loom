/**
 * CER-574: "changed since you looked" markers. Each page remembers the event seq it last showed (in this browser);
 * a row whose newest change is after it carries a marker until the page is looked at again.
 */
import { SvelteMap } from 'svelte/reactivity';

const KEY = 'loom-seen';

function load(): Record<string, number> {
  try {
    return JSON.parse(localStorage.getItem(KEY) ?? '{}') as Record<string, number>;
  } catch {
    return {};
  }
}

const marks = new SvelteMap<string, number>(Object.entries(load()));

/** The seq the page `key` showed when it was last looked at; 0 when never. */
export function seenAt(key: string): number {
  return marks.get(key) ?? 0;
}

/** True when a change at `seq` is newer than the page's last look. A page never looked at marks nothing. */
export function isNew(key: string, seq: number | null | undefined): boolean {
  const at = seenAt(key);
  return at > 0 && seq != null && seq > at;
}

/** Records that the page `key` now shows everything up to `seq`. */
export function markSeen(key: string, seq: number) {
  if (seq <= seenAt(key)) return;
  marks.set(key, seq);
  try {
    localStorage.setItem(KEY, JSON.stringify(Object.fromEntries(marks)));
  } catch {
    // private mode
  }
}
