// Where each street stands on screen: loom places districts on a ring and homes by the room map, which keeps
// routing distances but leaves most of the island empty. The town draws them packed instead: each street as wide
// as its homes plus its tower, the busiest nearest the plaza, a quiet repo a tower alone at the edge. Homes keep
// loom's west-to-east order. Pure: the model applies it after every change.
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
}

/** A street with nobody home is its tower on a small lawn, wide enough for its name and who worked there last. */
export const QUIET_W = 24;

/** A street's width: its lots and its tower. */
export const streetW = (lots: number) => (lots ? lots * LOT_W + TOWER_W + 2 : QUIET_W);

/** Each district's spot: the ones with most homes first, then the ones with most shipped, each on the row whose
 *  far end is nearest the middle, so the town stays as narrow as it can. */
export function arrange(districts: DistrictView[], homes: (id: string) => number): Map<string, Spot> {
  const order = [...districts].sort((a, b) => homes(b.id) - homes(a.id) || b.shipped + b.review - (a.shipped + a.review) || a.id.localeCompare(b.id));
  const ends = STARTS.map((s) => s.from);
  const out = new Map<string, Spot>();
  for (const d of order) {
    const lots = homes(d.id);
    const w = streetW(lots);
    let k = 0;
    for (let i = 1; i < STARTS.length; i++) if (ends[i] + w < ends[k] + w - 0.01) k = i;
    const row = STARTS[k];
    out.set(d.id, { x: row.side * (ends[k] + w / 2), z: row.z, lots });
    ends[k] += w + GAP;
  }
  return out;
}

/** Which way a street's tower stands: its outer end, away from the avenue. */
export const outward = (d: Pick<DistrictView, 'x'>) => (d.x < 0 ? -1 : 1);

/** A street's lots, west to east, between the avenue and its tower. */
export function lotsIn(d: Pick<DistrictView, 'x' | 'z' | 'lots'>): Lot[] {
  const mid = d.x - outward(d) * (TOWER_W / 2 + 0.5);
  return Array.from({ length: d.lots }, (_, i) => ({ x: mid + (i - (d.lots - 1) / 2) * LOT_W, z: d.z, pinned: false }));
}
