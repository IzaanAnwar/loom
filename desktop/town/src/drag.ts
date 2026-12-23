// Carrying a roommate to another desk: which pod a point or an arrow key lands on, what the drop does (a pin,
// and a swap with whoever sits there) and what it changes about who hears whom first. Pure.
import { hearingOrder, lotAt, type Floor, type Point } from './layout';
import { mateOf, tieOf, type Room } from './roster';
import type { Desk } from './types';

/** The pod nearest a floor point (the rug's centre sits a little in front of the lot's point). */
export function nearestPod(f: Floor, pods: Set<number>, p: Point): number {
  let best = -1,
    bd = Infinity;
  for (const i of pods) {
    const l = f.lots[i];
    const d = Math.hypot(l.x - p.x, l.z - 0.3 - p.z);
    if (d < bd) {
      bd = d;
      best = i;
    }
  }
  return best;
}

export type Arrow = 'ArrowLeft' | 'ArrowRight' | 'ArrowUp' | 'ArrowDown';
const DIRS: Record<Arrow, Point> = { ArrowLeft: { x: -1, z: 0 }, ArrowRight: { x: 1, z: 0 }, ArrowUp: { x: 0, z: -1 }, ArrowDown: { x: 0, z: 1 } };

/** The pod an arrow key moves a selected desk to: the nearest one that way, else it stays. */
export function stepPod(f: Floor, pods: Set<number>, from: number, key: Arrow): number {
  const d = DIRS[key],
    at = f.lots[from];
  let best = from,
    bs = Infinity;
  for (const i of pods) {
    if (i === from) continue;
    const l = f.lots[i];
    const along = (l.x - at.x) * d.x + (l.z - at.z) * d.z;
    if (along < 0.5) continue;
    const across = Math.abs((l.x - at.x) * d.z - (l.z - at.z) * d.x);
    const score = along + 2 * across;
    if (score < bs) {
      bs = score;
      best = i;
    }
  }
  return best;
}

export interface Drop {
  who: string;
  lot: number;
  to: Desk;
  /** The roommate already at that desk, who takes the dropped one's old desk. */
  swap?: string;
}

/** What dropping `who` on `lot` does. Null when it would not move. */
export function dropOn(room: Room, f: Floor, who: string, lot: number): Drop | null {
  const m = mateOf(room, who);
  const l = f.lots[lot];
  if (!m || !l || lotAt(f, m.desk) === lot) return null;
  const other = room.mates.find((o) => o !== m && lotAt(f, o.desk) === lot);
  return { who, lot, to: { x: l.x, z: l.z, pinned: true }, swap: other?.handle };
}

/** Every desk as it would stand after `drop`. */
function desksAfter(room: Room, drop: Drop | null): { handle: string; at: Point }[] {
  const moved = drop ? mateOf(room, drop.who)?.desk : undefined;
  return room.mates.map((m) => {
    if (drop && m.handle === drop.who) return { handle: m.handle, at: drop.to };
    if (drop && moved && m.handle === drop.swap) return { handle: m.handle, at: moved };
    return { handle: m.handle, at: m.desk };
  });
}

/** Who `who` hears first today, and after the drop. */
export function hearsFirst(room: Room, who: string, drop: Drop | null): string[] {
  const desks = desksAfter(room, drop);
  const me = desks.find((d) => d.handle === who);
  return me ? hearingOrder(who, me.at, desks, tieOf(room)) : [];
}

/** The hint while carrying: what this drop would change about who `who` hears first. */
export function dropHint(room: Room, f: Floor, who: string, lot: number): string {
  const today = hearsFirst(room, who, null);
  const drop = dropOn(room, f, who, lot);
  if (!drop) return today.length ? `${who} stays put and hears ${today[0]} first` : `${who} stays put`;
  const after = hearsFirst(room, who, drop);
  if (!after.length) return `Drop here to pin ${who}'s desk`;
  const then = after[1] ? `, then ${after[1]}` : '';
  const was = today[0] && today[0] !== after[0] ? ` (today: ${today[0]} first)` : '';
  const swap = drop.swap ? `; ${drop.swap} takes ${who}'s desk` : '';
  return `Drop here and ${who} hears ${after[0]} first${then}${was}${swap}`;
}
