// The office's floor plan in metres: lots from loom's desk spots, seats inside a lot, the aisles people walk,
// and the fixed places (entrance, coffee corner, the owner's office and its door queue). Pure: no three.js.

export interface Point {
  x: number;
  z: number;
}

/** A place to sit or stand and the way it faces (radians about y; 0 faces +z, toward the camera). */
export interface Seat extends Point {
  rot: number;
}

export interface Bounds {
  x0: number;
  x1: number;
  z0: number;
  z1: number;
  cx: number;
  cz: number;
}

export interface Floor {
  pitch: number;
  lots: Point[];
  /** The x of each walking lane between lot columns, left to right. */
  lanes: number[];
  /** The z of each aisle between lot rows, back to front. */
  aisles: number[];
  bounds: Bounds;
  entrance: Point;
  coffeeTable: Point;
  coffee: Seat[];
  ownerSeat: Seat;
  ownerDesk: Point;
  /** The glass office's left wall and front wall. */
  office: { x0: number; z1: number };
  doorQueue: Seat[];
  boardRight: number;
  meeting: Point;
}

/** A desk this close to a spot sits at that spot (loom's `SAME_SPOT`). */
export const SAME_SPOT = 1.5;
export const DEFAULT_PITCH = 6.6;
/** Helper desk columns, relative to the lot's centre. */
export const HELPER_XS = [-1.3, 0, 1.3];
/** Seats per lot for helpers: two facing rows of three. */
export const HELPER_SEATS = 6;
export const DOOR_QUEUE = 6;

export const dist = (a: Point, b: Point) => Math.hypot(a.x - b.x, a.z - b.z);

/** The spot pitch: the smallest gap between two spots' x or z, else loom's 6.6 m. */
function pitchOf(points: Point[]): number {
  let best = Infinity;
  for (const a of points)
    for (const b of points) {
      for (const d of [Math.abs(a.x - b.x), Math.abs(a.z - b.z)]) if (d > 0.5 && d < best) best = d;
    }
  return Number.isFinite(best) ? best : DEFAULT_PITCH;
}

const uniq = (xs: number[]) => [...new Set(xs.map((x) => Math.round(x * 100) / 100))].sort((a, b) => a - b);

/** Lanes run between columns and past the outer ones. */
function lanesOf(cols: number[], pitch: number): number[] {
  if (!cols.length) return [-pitch / 2, pitch / 2];
  const out = [cols[0] - pitch / 2];
  for (let i = 1; i < cols.length; i++) out.push((cols[i - 1] + cols[i]) / 2);
  out.push(cols[cols.length - 1] + pitch / 2);
  return out;
}

/** The floor for loom's spots plus any desk pinned away from a spot (it gets a lot of its own). */
export function floorOf(spots: Point[], desks: Point[] = []): Floor {
  const lots: Point[] = spots.map((s) => ({ x: s.x, z: s.z }));
  for (const d of desks) if (!lots.some((l) => dist(l, d) < SAME_SPOT)) lots.push({ x: d.x, z: d.z });
  if (!lots.length) lots.push({ x: 0, z: 0 });
  const pitch = pitchOf(lots);
  const lanes = lanesOf(uniq(lots.map((l) => l.x)), pitch);
  const aisles = lanesOf(uniq(lots.map((l) => l.z)), pitch);
  const minX = Math.min(...lots.map((l) => l.x)),
    maxX = Math.max(...lots.map((l) => l.x));
  const minZ = Math.min(...lots.map((l) => l.z)),
    maxZ = Math.max(...lots.map((l) => l.z));
  const x0 = minX - pitch / 2 - 4.4,
    x1 = maxX + pitch / 2 + 6.9,
    z0 = minZ - pitch / 2 - 1.4,
    z1 = maxZ + pitch / 2 + 3.4;
  const bounds = { x0, x1, z0, z1, cx: (x0 + x1) / 2, cz: (z0 + z1) / 2 };
  const cz = Math.min(z1 - 6.2, bounds.cz + 1.2);
  const coffeeTable = { x: x0 + 2.9, z: cz };
  const coffee = Array.from({ length: 6 }, (_, k) => {
    const a = -0.5 + k * 1.05;
    return { x: coffeeTable.x + Math.cos(a) * 0.95, z: coffeeTable.z + Math.sin(a) * 0.95, rot: Math.atan2(-Math.cos(a), -Math.sin(a)) };
  });
  const ox0 = x1 - 6.3,
    oz1 = z0 + 5.6;
  const ownerDesk = { x: x1 - 3.0, z: z0 + 2.2 };
  const qx = ox0 + 0.8;
  const doorQueue = Array.from({ length: DOOR_QUEUE }, (_, k) => ({
    x: qx + (k % 3) * 2.0,
    z: oz1 + 0.8 + (k % 2) * 0.6 + Math.floor(k / 3) * 1.7,
    rot: Math.PI,
  }));
  return {
    pitch,
    lots,
    lanes,
    aisles,
    bounds,
    entrance: { x: x0 + 1.1, z: z1 - 2.6 },
    coffeeTable,
    coffee,
    ownerSeat: { x: ownerDesk.x, z: ownerDesk.z - 0.85, rot: 0 },
    ownerDesk,
    office: { x0: ox0, z1: oz1 },
    doorQueue,
    boardRight: x1 - 0.3,
    meeting: { x: x1 - 3.4, z: z1 - 3.6 },
  };
}

/** The lot a desk sits at, or -1. */
export function lotAt(f: Floor, p: Point): number {
  let best = -1,
    bd = SAME_SPOT;
  f.lots.forEach((l, i) => {
    const d = dist(l, p);
    if (d < bd) {
      bd = d;
      best = i;
    }
  });
  return best;
}

/** A seat in a lot: `idx` -1 is the session's own desk at the back, 0-2 the front helper row, 3-5 the back one. */
export function seatOf(f: Floor, lot: number, idx: number): Seat {
  const l = f.lots[lot];
  if (idx < 0) return { x: l.x, z: l.z - 2.3, rot: 0 };
  if (idx < 3) return { x: l.x + HELPER_XS[idx], z: l.z - 0.78, rot: 0 };
  return { x: l.x + HELPER_XS[idx - 3], z: l.z + 1.5, rot: Math.PI };
}

/** Desk pods: each roommate's lot, plus while a roommate is carried one spare, the free lot nearest everyone.
 *  Every other lot is a lounge. */
export function podsOf(f: Floor, taken: number[], spare = false): Set<number> {
  const pods = new Set(taken.filter((i) => i >= 0));
  const free = f.lots.map((_, i) => i).filter((i) => !pods.has(i));
  if (spare && free.length) {
    const cost = (i: number) => [...pods].reduce((a, j) => a + dist(f.lots[i], f.lots[j]), 0);
    free.sort((a, b) => cost(a) - cost(b) || a - b);
    pods.add(free[0]);
  }
  return pods;
}

/** One end of a walk: where it stands, the lane point it joins the aisles at (else the nearer side), its facing. */
export interface End {
  pt: Point;
  lane?: Point;
  face?: number;
}

export function seatEnd(f: Floor, lot: number, idx: number): End {
  const s = seatOf(f, lot, idx);
  return { pt: { x: s.x + (idx < 0 ? 0.62 : 0), z: s.z } };
}

/** Beside a roommate's or helper's desk, facing it. */
export function visitEnd(f: Floor, lot: number, idx: number): End {
  const s = seatOf(f, lot, idx);
  const pt = idx >= 0 ? { x: s.x + 0.72, z: s.z + (idx < 3 ? 0.1 : -0.1) } : { x: s.x + 1.5, z: s.z + 0.45 };
  return { pt, face: -Math.PI / 2 };
}

/** Beside someone waiting at the owner's door. */
export function visitDoorEnd(f: Floor, k: number): End {
  const q = f.doorQueue[k];
  const pt = { x: q.x - 0.75, z: q.z + 1.15 };
  return { pt, lane: { x: f.lanes[f.lanes.length - 1], z: pt.z }, face: Math.PI / 2 };
}

export function doorQueueEnd(f: Floor, k: number): End {
  const q = f.doorQueue[k];
  return { pt: q, lane: { x: f.lanes[f.lanes.length - 1], z: q.z }, face: q.rot };
}

export function coffeeEnd(f: Floor, k: number): End {
  const c = f.coffee[k];
  return { pt: c, lane: { x: f.lanes[0], z: c.z }, face: c.rot };
}

export function entranceEnd(f: Floor): End {
  return { pt: f.entrance, lane: { x: f.lanes[0], z: f.entrance.z } };
}

/** A teammate on another laptop: the message is carried to the entrance. */
export function teammateEnd(f: Floor): End {
  const pt = { x: f.entrance.x + 0.2, z: f.entrance.z - 0.6 };
  return { pt, lane: { x: f.lanes[0], z: pt.z }, face: -Math.PI / 2 };
}

const nearest = (xs: number[], v: number) => xs.reduce((b, x) => (Math.abs(x - v) < Math.abs(b - v) ? x : b), xs[0]);

/** Leaves a desk by the lane on the side facing the other end. */
function laneToward(f: Floor, e: End, other: End): Point {
  if (e.lane) return e.lane;
  const p = e.pt;
  let lo = f.lanes[0],
    hi = f.lanes[f.lanes.length - 1];
  for (const l of f.lanes) {
    if (l <= p.x && l > lo) lo = l;
    if (l >= p.x && l < hi) hi = l;
  }
  const ox = (other.lane ?? other.pt).x;
  const lane = Math.abs(ox - lo) + Math.abs(p.x - lo) <= Math.abs(ox - hi) + Math.abs(p.x - hi) ? lo : hi;
  return { x: lane, z: p.z };
}

/** A Manhattan route over the aisles: out to a lane, along an aisle to the other lane, in to the other end. */
export function route(f: Floor, a: End, b: End): Point[] {
  const ea = laneToward(f, a, b),
    eb = laneToward(f, b, a);
  const pts: Point[] = [a.pt, ea];
  if (Math.abs(ea.x - eb.x) > 0.01) {
    const z = nearest(f.aisles, ea.z);
    pts.push({ x: ea.x, z }, { x: eb.x, z });
  }
  pts.push(eb, b.pt);
  return pts.filter((p, i) => i === 0 || dist(p, pts[i - 1]) > 0.02);
}

export function pathLength(pts: Point[]): number {
  let len = 0;
  for (let i = 1; i < pts.length; i++) len += dist(pts[i], pts[i - 1]);
  return len;
}

/** The point `d` metres along a path, and the heading there. */
export function pathPoint(pts: Point[], d: number): Point & { dir: number } {
  for (let i = 1; i < pts.length; i++) {
    const a = pts[i - 1],
      b = pts[i],
      l = dist(a, b);
    if (d <= l || i === pts.length - 1) {
      const t = l ? Math.min(1, d / l) : 1;
      return { x: a.x + (b.x - a.x) * t, z: a.z + (b.z - a.z) * t, dir: Math.atan2(b.x - a.x, b.z - a.z) };
    }
    d -= l;
  }
  return { ...pts[0], dir: 0 };
}

/** Who a desk at `from` hears first, as loom orders it: nearest desk first (within 5 cm is equal), then the
 *  stronger tie, then the handle. */
export function hearingOrder(
  handle: string,
  from: Point,
  desks: { handle: string; at: Point }[],
  tie: (a: string, b: string) => number,
): string[] {
  return desks
    .filter((d) => d.handle !== handle)
    .map((d) => ({ h: d.handle, d: dist(d.at, from), w: tie(handle, d.handle) }))
    .sort((a, b) => (Math.abs(a.d - b.d) > 0.05 ? a.d - b.d : b.w - a.w || a.h.localeCompare(b.h)))
    .map((x) => x.h);
}
