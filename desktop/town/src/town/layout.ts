// Where things stand in the town, in world metres: district pads and their lots, a home's workshop seats, the
// roads between them and the shared places around the plaza. Districts and lots are placed by loom; this file
// only lays out what follows from them.
import { LOT_W, TOWER_W, lotsIn, outward, streetW } from './place';
import type { DistrictView, Lot, ResidentView } from './types';

export { LOT_W };
export const PAD_D = 18;
/** The east-west avenue and the north-south avenue cross at the plaza, the town's centre. */
export const PLAZA_R = 11;

export interface Rect {
  x0: number;
  z0: number;
  x1: number;
  z1: number;
}

export interface Road {
  x1: number;
  z1: number;
  x2: number;
  z2: number;
  w: number;
}

export interface Places {
  owner: { x: number; z: number };
  ownerDoor: { x: number; z: number };
  hall: { x: number; z: number };
  board: { x: number; z: number };
  ideas: { x: number; z: number };
  waterTower: { x: number; z: number };
  yard: { x: number; z: number; w: number; d: number };
  memory: { z: number };
}

export interface TownLayout {
  /** The island's half extents. */
  halfW: number;
  halfD: number;
  southStreet: number;
  roads: Road[];
  places: Places;
  /** Areas trees keep out of. */
  taken: Rect[];
}

export const padSize = (d: Pick<DistrictView, 'lots'>) => ({ w: streetW(d.lots), d: PAD_D });

/** The lots of a district, west to east: one per home. */
export const lotsOf = (d: Pick<DistrictView, 'x' | 'z' | 'lots'>): Lot[] => lotsIn(d);

/** A district's tower: in line with its homes, at the street's outer end. */
export function towerAt(d: Pick<DistrictView, 'x' | 'z' | 'lots'>) {
  const side = outward(d);
  return { x: d.x + side * (padSize(d).w / 2 - 1 - TOWER_W / 2), z: d.z - 3.6, side };
}

/** The lot of `lots` nearest to (x, z), by index. */
export function nearestLot(lots: Lot[], x: number, z: number): number {
  let best = -1,
    dist = Infinity;
  lots.forEach((l, i) => {
    const d = Math.hypot(l.x - x, l.z - z);
    if (d < dist) [best, dist] = [i, d];
  });
  return best;
}

const HELPER_X = [-3.9, -1.3, 1.3, 3.9];

/** A helper's stall in front of its session's home: two rows of four. */
export function seatAt(home: Lot, seat: number): { x: number; z: number } {
  const i = Math.max(0, seat) % 8;
  return { x: home.x + HELPER_X[i % 4], z: home.z + (i < 4 ? 2.55 : 5.0) };
}

/** The coffee corner beside a home: a counter, and spots round it facing it, the nearest first. */
export const COFFEE = { x: -3.85, z: -3.4 };
const CUP_SPOTS: [number, number][] = [
  [-3.85, -2.35], [-3.85, -4.45], [-4.4, -1.55], [-3.3, -1.55], [-4.4, -5.25], [-3.3, -5.25], [-3.85, -0.75], [-3.85, -6.0],
];

/** Where the `i`th idle helper of a home drinks its coffee, facing the counter. */
export function coffeeAt(home: Lot, i: number): { x: number; z: number; yaw: number } {
  const [dx, dz] = CUP_SPOTS[i % CUP_SPOTS.length];
  return { x: home.x + dx, z: home.z + dz, yaw: Math.atan2(COFFEE.x - dx, COFFEE.z - dz) };
}

/** The session's own desk, on its porch. */
export const porchAt = (home: Lot) => ({ x: home.x, z: home.z - 1.15 });

/** Where a resident stands now: a session at its porch desk, a helper at its stall, by its session's lot. */
export function standOf(r: ResidentView, parentLot?: Lot): { x: number; z: number } | null {
  if (r.kind === 'session' && r.lot) return porchAt(r.lot);
  if (r.kind === 'helper' && parentLot) return seatAt(parentLot, r.seat ?? 0);
  return null;
}

/** The roads and places that follow from the districts: the avenues cross at the plaza, northern districts reach
 *  the avenue by a stub, southern ones the south street. */
export function layoutOf(districts: DistrictView[]): TownLayout {
  let minX = -40,
    maxX = 40,
    maxZ = 26;
  const taken: Rect[] = [];
  for (const d of districts) {
    const { w, d: dp } = padSize(d);
    minX = Math.min(minX, d.x - w / 2);
    maxX = Math.max(maxX, d.x + w / 2);
    maxZ = Math.max(maxZ, d.z + dp / 2);
    taken.push({ x0: d.x - w / 2 - 1, z0: d.z - dp / 2 - 13, x1: d.x + w / 2 + 1, z1: d.z + dp / 2 + 1 });
  }
  const southStreet = Math.max(32, maxZ + 7);
  // the island ends a short walk past the outermost street
  const halfW = Math.max(36, Math.max(-minX, maxX) + 7);
  const memory = southStreet + 6.4;
  const halfD = Math.max(47, (memory + 8 + 47) / 2);
  const roads: Road[] = [
    { x1: -halfW + 6, z1: 0, x2: halfW - 6, z2: 0, w: 5 },
    { x1: 0, z1: -27, x2: 0, z2: southStreet, w: 5 },
    { x1: -halfW + 9, z1: southStreet, x2: halfW - 9, z2: southStreet, w: 4 },
  ];
  // a connector from the avenue to the south street on each side, inside the outermost districts
  for (const d of districts.filter((x) => x.z > 0)) {
    const { w } = padSize(d);
    const x = d.x < 0 ? d.x + w / 2 + 2.5 : d.x - w / 2 - 2.5;
    if (Math.abs(x) > 8 && !roads.some((r) => r.x1 === r.x2 && Math.abs(r.x1 - x) < 6)) roads.push({ x1: x, z1: 0, x2: x, z2: southStreet, w: 3.2 });
  }
  const places: Places = {
    owner: { x: 0, z: -35 },
    ownerDoor: { x: 0, z: -30.2 },
    hall: { x: -13, z: -15 },
    board: { x: -6.8, z: -6.6 },
    ideas: { x: 6.8, z: -6.6 },
    waterTower: { x: 18, z: -31 },
    yard: { x: 12, z: 19.5, w: 14, d: 15 },
    memory: { z: memory },
  };
  taken.push(
    { x0: -halfW, z0: -3.5, x1: halfW, z1: 3.5 },
    { x0: -3.5, z0: -28, x1: 3.5, z1: southStreet + 4 },
    { x0: -halfW, z0: southStreet - 2.5, x1: halfW, z1: southStreet + 2.5 },
    { x0: -13, z0: -13, x1: 13, z1: 13 },
    { x0: -12, z0: -40.5, x1: 12, z1: -25 },
    { x0: -21, z0: -22, x1: -5, z1: -8 },
    { x0: 14, z0: -35, x1: 22, z1: -27 },
    { x0: 4, z0: 11, x1: 20, z1: 28 },
    { x0: -36, z0: memory - 6, x1: 36, z1: memory + 5 },
  );
  for (const r of roads) taken.push({ x0: Math.min(r.x1, r.x2) - r.w, z0: Math.min(r.z1, r.z2) - r.w, x1: Math.max(r.x1, r.x2) + r.w, z1: Math.max(r.z1, r.z2) + r.w });
  return { halfW, halfD, southStreet, roads, places, taken };
}

/** Whether (x, z) is clear of every taken area by `margin`. */
export const isFree = (taken: Rect[], x: number, z: number, margin = 1.6) =>
  !taken.some((t) => x > t.x0 - margin && x < t.x1 + margin && z > t.z0 - margin && z < t.z1 + margin);

/** The island's centre on z: the town reaches from the owner's house in the north to memory lane in the south. */
export const islandCentreZ = (l: TownLayout) => (l.places.memory.z + 8 - 47) / 2;
