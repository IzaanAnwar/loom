// Where each street stands on screen: loom places districts on a ring and homes by the room map, which keeps
// routing distances but leaves most of the island empty. The town draws them packed instead: each street as wide
// as its homes plus its tower, the busiest nearest the plaza, a quiet repo a tower alone at the edge, each keeping
// its place as sessions come and go. Homes keep loom's west-to-east order. Pure: the model applies it after every
// change.
import type { DistrictView, Lot } from './types';

export const LOT_W = 10.5;
/** A tower's slot at the outer end of its street. */
export const TOWER_W = 9;
/** Between two streets on the same side. */
const GAP = 3;
/** The rows north and south of the avenue, by their centre. */
const NORTH_Z = -19;
const SOUTH_Z = 19;

/** Where the shared places leave room: each row starts this far out, on its side. */
const STARTS: { side: -1 | 1; z: number; from: number }[] = [
  { side: -1, z: SOUTH_Z, from: 15 },
  { side: 1, z: SOUTH_Z, from: 22 },
  { side: -1, z: NORTH_Z, from: 23 },
  { side: 1, z: NORTH_Z, from: 23 },
];

export interface Spot {
  x: number;
  z: number;
  lots: number;
  /** Which of the four rows it stands on. */
  row: number;
  /** The width it is given on its row: its own, and room for a home or two more, so a session starting or ending
   *  moves no other street. */
  room: number;
}

/** A street with nobody home is its tower on a small lawn, wide enough for its name and who worked there last. */
export const QUIET_W = 24;

/** A street's width: its lots and its tower. */
export const streetW = (lots: number) => (lots ? lots * LOT_W + TOWER_W + 2 : QUIET_W);

/** The room a street is given: what it had while it still fits with at most two lots to spare, else its width and
 *  one lot more. A quiet street's lawn already fits a first home. */
function roomFor(w: number, had?: number): number {
  if (had !== undefined && had >= w && had <= w + 2 * LOT_W) return had;
  return w === QUIET_W ? w : w + LOT_W;
}

/** Each district's spot. A street keeps its row and its place along it from `prev`; a new one goes on the row
 *  whose far end is nearest the middle, the ones with most homes first, then the ones with most shipped, so the
 *  town starts as narrow as it can. Along a row each street starts at its inner end and grows outward into its
 *  room. */
export function arrange(districts: DistrictView[], homes: (id: string) => number, prev?: ReadonlyMap<string, Spot>): Map<string, Spot> {
  const busiest = (a: DistrictView, b: DistrictView) => homes(b.id) - homes(a.id) || b.shipped + b.review - (a.shipped + a.review) || a.id.localeCompare(b.id);
  const rows: { id: string; w: number; room: number }[][] = STARTS.map(() => []);
  const kept = districts.filter((d) => prev?.has(d.id)).sort((a, b) => Math.abs(prev!.get(a.id)!.x) - Math.abs(prev!.get(b.id)!.x) || a.id.localeCompare(b.id));
  for (const d of kept) {
    const w = streetW(homes(d.id));
    const had = prev!.get(d.id)!;
    rows[had.row].push({ id: d.id, w, room: roomFor(w, had.room) });
  }
  const ends = rows.map((r, k) => r.reduce((end, s) => end + s.room + GAP, STARTS[k].from));
  for (const d of districts.filter((x) => !prev?.has(x.id)).sort(busiest)) {
    const w = streetW(homes(d.id));
    const room = roomFor(w);
    let k = 0;
    for (let i = 1; i < STARTS.length; i++) if (ends[i] < ends[k] - 0.01) k = i;
    rows[k].push({ id: d.id, w, room });
    ends[k] += room + GAP;
  }
  const out = new Map<string, Spot>();
  rows.forEach((row, k) => {
    const { side, z, from } = STARTS[k];
    let end = from;
    for (const s of row) {
      out.set(s.id, { x: side * (end + s.w / 2), z, lots: homes(s.id), row: k, room: s.room });
      end += s.room + GAP;
    }
  });
  return out;
}

/** Which way a street's tower stands: its outer end, away from the avenue. */
export const outward = (d: Pick<DistrictView, 'x'>) => (d.x < 0 ? -1 : 1);

/** A street's lots, west to east, between the avenue and its tower. */
export function lotsIn(d: Pick<DistrictView, 'x' | 'z' | 'lots'>): Lot[] {
  const mid = d.x - outward(d) * (TOWER_W / 2 + 0.5);
  return Array.from({ length: d.lots }, (_, i) => ({ x: mid + (i - (d.lots - 1) / 2) * LOT_W, z: d.z, pinned: false }));
}
