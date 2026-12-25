// Picking on the CPU: a hash of 4 m cells over what can be clicked (residents, homes, places), so a pointer
// move costs one cell lookup, never a raycast over the whole town; bodies and houses are met where they stand up
// from the ground, so a click on a wall or a head picks what it shows.
import type * as THREE from 'three';
import type { SceneSpec } from './spec';
export const CELL_M = 4;

export interface Pickable {
  key: string;
  x: number;
  z: number;
  /** Its radius on the ground, in metres. */
  r: number;
  /** Ties go to the higher. */
  rank: number;
}

export class PickGrid {
  private cells = new Map<string, Pickable[]>();

  constructor(items: Iterable<Pickable>) {
    for (const p of items) {
      const c0 = Math.floor((p.x - p.r) / CELL_M),
        c1 = Math.floor((p.x + p.r) / CELL_M),
        r0 = Math.floor((p.z - p.r) / CELL_M),
        r1 = Math.floor((p.z + p.r) / CELL_M);
      for (let c = c0; c <= c1; c++)
        for (let r = r0; r <= r1; r++) {
          const k = `${c},${r}`;
          const list = this.cells.get(k);
          if (list) list.push(p);
          else this.cells.set(k, [p]);
        }
    }
  }

  /** What is under the ground point (x, z): the highest rank, then the nearest centre. */
  at(x: number, z: number): Pickable | null {
    const list = this.cells.get(`${Math.floor(x / CELL_M)},${Math.floor(z / CELL_M)}`);
    let best: Pickable | null = null,
      bestD = Infinity;
    for (const p of list ?? []) {
      const d = Math.hypot(p.x - x, p.z - z);
      if (d > p.r) continue;
      if (!best || p.rank > best.rank || (p.rank === best.rank && d < bestD)) [best, bestD] = [p, d];
    }
    return best;
  }
}

/** A body's size for picking, as an upright cylinder: radius and height in metres. */
const BODY = { session: [0.8, 1.9], helper: [0.7, 1.6] } as const;
/** A house as drawn (voxel/homes.ts), as a box beside its lot's centre: its walls, roof and base. */
const HOUSE = { x0: -3, x1: 3, z0: -7.1, z1: -2.4, h: 6.2 };

/** How much nearer than a house a body counts: one standing at its porch or in a doorway wins over the wall around
 *  it, one behind a wall does not. */
const BODY_FIRST_M = 1.5;

/** The resident whose body or house `ray` meets first; a body counts a little nearer than it is. */
export function standingAt(ray: Pick<THREE.Ray, 'origin' | 'direction'>, spec: SceneSpec): string | null {
  let best: { id: string; t: number } | null = null;
  const consider = (id: string, t: number | null) => {
    if (t !== null && (!best || t < best.t)) best = { id, t };
  };
  for (const n of spec.residents.values()) {
    const [r, h] = BODY[n.kind];
    const t = upright(ray, n.x, n.z, r, h);
    consider(n.id, t === null ? null : t - BODY_FIRST_M);
  }
  for (const home of spec.homes.values()) consider(home.id, boxed(ray, home.x + HOUSE.x0, home.x + HOUSE.x1, home.z + HOUSE.z0, home.z + HOUSE.z1, HOUSE.h));
  return (best as { id: string } | null)?.id ?? null;
}

/** Where along `ray` it first meets an upright cylinder standing on the ground at (x, z), or null. */
function upright(ray: Pick<THREE.Ray, 'origin' | 'direction'>, x: number, z: number, r: number, h: number): number | null {
  const { origin: o, direction: d } = ray;
  let first: number | null = null;
  const take = (t: number) => {
    if (t >= 0 && (first === null || t < first)) first = t;
  };
  // the side
  const ox = o.x - x,
    oz = o.z - z;
  const a = d.x * d.x + d.z * d.z,
    b = 2 * (ox * d.x + oz * d.z),
    c = ox * ox + oz * oz - r * r;
  const disc = b * b - 4 * a * c;
  if (a > 1e-9 && disc >= 0) {
    for (const t of [(-b - Math.sqrt(disc)) / (2 * a), (-b + Math.sqrt(disc)) / (2 * a)]) {
      const y = o.y + t * d.y;
      if (y >= 0 && y <= h) take(t);
    }
  }
  // the top, seen from above
  if (Math.abs(d.y) > 1e-9) {
    const t = (h - o.y) / d.y;
    const px = o.x + t * d.x - x,
      pz = o.z + t * d.z - z;
    if (px * px + pz * pz <= r * r) take(t);
  }
  return first;
}

/** Where along `ray` it first meets a box standing on the ground, x0..x1 by z0..z1 and `h` high, or null. */
function boxed(ray: Pick<THREE.Ray, 'origin' | 'direction'>, x0: number, x1: number, z0: number, z1: number, h: number): number | null {
  const { origin: o, direction: d } = ray;
  let near = 0,
    far = Infinity;
  for (const [p, v, lo, hi] of [[o.x, d.x, x0, x1], [o.y, d.y, 0, h], [o.z, d.z, z0, z1]]) {
    if (Math.abs(v) < 1e-9) {
      if (p < lo || p > hi) return null;
      continue;
    }
    const a = (lo - p) / v,
      b = (hi - p) / v;
    near = Math.max(near, Math.min(a, b));
    far = Math.min(far, Math.max(a, b));
    if (near > far) return null;
  }
  return near;
}
