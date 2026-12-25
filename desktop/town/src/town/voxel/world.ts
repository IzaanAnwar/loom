// The block town's world: the island, roads, plaza and fountain, district pads with their skyline towers and free
// lots, the owner's house, the town hall, the boards, the water tower, the yard, memory lane, lamps and trees.
// What the layout fixes merges into 48 m chunk meshes, a draw each, built once per layout. What loom's counts shape
// is a part of its own (each tower's top and crane, the hall's banners, the yard's sheds, memory lane's plaques),
// rebuilt alone when its count changes; tower floors are instances. Numbers on signs keep a slot.
import * as THREE from 'three';
import { islandCentreZ, isFree, lotsOf, padSize, type TownLayout } from '../layout';
import type { DistrictView, PlaqueView, ResidentView, Summary } from '../types';
import { PAL } from './atlas';
import { Blocks, releaseAfterUpload, setRange, type Mark, type VoxelMaterials } from './blocks';
import { fitText, FONT, wrap, type SignSheet, type Slot } from './signs';
import { makeSea } from './water';
import { day, when } from '../clock';

const CHUNK = 48;
/** Heights of the ground: the block you stand on. */
export const PAD_Y = 0.125;
const ROAD_Y = 0.0625,
  LANE_Y = 0.1875,
  PLAZA_Y = 0.09375;

export const mix = (a: string, b: string, t: number) => `#${new THREE.Color(a).lerp(new THREE.Color(b), t).getHexString()}`;
const sn = (v: number, q = 0.25) => Math.round(v / q) * q;
export const rng = (seed: number) => () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const inRR = (x: number, z: number, w: number, d: number, r: number) => {
  const ax = Math.abs(x) - (w / 2 - r),
    az = Math.abs(z) - (d / 2 - r);
  if (ax <= 0 || az <= 0) return Math.abs(x) <= w / 2 && Math.abs(z) <= d / 2;
  return ax * ax + az * az <= r * r;
};

export interface Lamp {
  bulb: Mark;
  small: boolean;
  x: number;
  z: number;
}

export interface Floors {
  day: THREE.InstancedMesh;
  night: THREE.InstancedMesh;
  ribbons: THREE.InstancedMesh;
}

/** A piece of the world shaped by loom's counts, rebuilt alone when its key changes. */
interface Part {
  key: string;
  meshes: THREE.Mesh[];
  lamps: Lamp[];
}

export interface VoxelWorld {
  group: THREE.Group;
  /** The parts by name: `tower:<district>`, `banners`, `sheds`, `plaques`. */
  parts: Map<string, Part>;
  /** Memory lane's sign slots, and which plaque each holds: a new plaque paints only the slot it takes. */
  laneSlots: (Slot | null)[];
  laneHolds: (string | null)[];
  /** The light last set, so a rebuilt part comes up lit as the rest. */
  lit: { night: boolean; storm: boolean };
  /** The static chunk meshes: stamped into the light field once, then their CPU copies are released. */
  chunks: THREE.Mesh[];
  sea: THREE.Mesh;
  /** The square the light field covers: its corner and side, in metres. */
  field: { x0: number; z0: number; size: number };
  lamps: Lamp[];
  ownerWins: Mark[];
  ownerLamp: Mark | null;
  pools: THREE.Mesh;
  floors: Floors;
  tank: THREE.Mesh;
  jet: THREE.Mesh;
  ownerBoard: Slot | null;
  everyone: Slot | null;
  /** What the boards, the tank (its drawn level) and the floors show now, so a repaint happens only on change. */
  shown: { need?: number; everyone?: string; disk?: number; floors?: string };
}

interface Ctx {
  M: VoxelMaterials;
  signs: SignSheet;
  lay: TownLayout;
  world: THREE.Group;
  lamps: Lamp[];
  ownerWins: Mark[];
}

/** A tower stands at the back corner of its district, away from the plaza. */
export function towerPos(d: DistrictView) {
  const { w } = padSize(d),
    side = d.x < 0 ? -1 : 1;
  return { x: d.x + side * (w / 2 - 3.2), z: d.z - 12.6, side };
}

/** The lane in front of a district's homes. */
export const laneZ = (d: DistrictView) => d.z + 8.1;

/* ============ the island ============ */
function terrain(c: Ctx, B: Blocks) {
  const { lay } = c,
    cz = islandCentreZ(lay),
    iw = lay.halfW * 2,
    id = lay.halfD * 2,
    ir = 14;
  const x0 = -Math.ceil(lay.halfW + 13),
    x1 = -x0,
    z0 = Math.floor(cz - lay.halfD - 15),
    z1 = Math.ceil(cz + lay.halfD + 15);
  const H = (x: number, z: number) => {
    const zz = z - cz;
    return inRR(x, zz, iw, id, ir) ? 0 : inRR(x, zz, iw + 8, id + 8, ir + 4) ? -2 : inRR(x, zz, iw + 22, id + 22, ir + 11) ? -3 : null;
  };
  const topTile = (h: number) => (h === 0 ? 'grass' : 'sand');
  const sideLayers = (hTop: number, hLow: number) => {
    const out: [number, number, string][] = [];
    for (let y = hTop; y > hLow; y--) out.push([y - 1, y, hTop === 0 ? (y === 0 ? 'grassSide' : 'dirt') : hTop === -2 ? 'sand' : 'stone']);
    return out;
  };
  // the height of each 1 m cell, in a grid one cell wider than the island on every side; NONE is sea
  const NONE = -128,
    W = x1 - x0 + 2,
    D = z1 - z0 + 2;
  const h = new Int8Array(W * D).fill(NONE);
  const at = (x: number, z: number) => x - x0 + 1 + (z - z0 + 1) * W;
  for (let x = x0; x < x1; x++)
    for (let z = z0; z < z1; z++) {
      const v = H(x + 0.5, z + 0.5);
      if (v !== null) h[at(x, z)] = v;
    }
  const height = (x: number, z: number) => {
    const v = h[at(x, z)];
    return v === NONE ? undefined : v;
  };
  // tops, merged along x into runs of one height
  for (let z = z0; z < z1; z++) {
    let run: { x: number; h: number } | null = null;
    for (let x = x0; x <= x1; x++) {
      const v = height(x, z);
      if (run && (v !== run.h || x === x1)) {
        B.box(run.x, run.h - 0.0001, z, x, run.h, z + 1, { top: topTile(run.h) }, '#ffffff', { faces: ['py'] });
        run = null;
      }
      if (v !== undefined && !run && x < x1) run = { x, h: v };
    }
  }
  // cliff and shore sides wherever a neighbour is lower
  const sides: [number, number, 'px' | 'nx' | 'pz' | 'nz'][] = [[1, 0, 'px'], [-1, 0, 'nx'], [0, 1, 'pz'], [0, -1, 'nz']];
  for (let x = x0; x < x1; x++)
    for (let z = z0; z < z1; z++) {
      const v = height(x, z);
      if (v === undefined) continue;
      for (const [dx, dz, f] of sides) {
        const n = height(x + dx, z + dz) ?? -6;
        if (n >= v) continue;
        for (const [ya, yb, t] of sideLayers(v, Math.max(n, -6))) B.box(x, ya, z, x + 1, yb, z + 1, { [f]: t }, ya < -2.4 ? '#B7C9C4' : '#ffffff', { faces: [f], ao: 1 });
      }
    }
  // the sea is one shaded quad (water.ts): it reads its depth and its foam line from the light field
}

function roads(c: Ctx, B: Blocks) {
  for (const r of c.lay.roads) {
    const hw = r.w / 2;
    if (r.z1 === r.z2) B.box(Math.min(r.x1, r.x2) - hw, 0, r.z1 - hw, Math.max(r.x1, r.x2) + hw, ROAD_Y, r.z1 + hw, 'cobble');
    else B.box(r.x1 - hw, 0, Math.min(r.z1, r.z2) - hw, r.x1 + hw, ROAD_Y, Math.max(r.z1, r.z2) + hw, 'cobble');
  }
}

function plaza(B: Blocks, WB: Blocks) {
  // a disc of flagstones in 0.5 m rows, a terracotta ring at its rim, the fountain at its heart
  const R = 11,
    q = 0.5;
  for (let z = -R; z < R; z += q) {
    const zc = z + q / 2,
      half = Math.sqrt(Math.max(0, R * R - zc * zc));
    if (!half) continue;
    const xe = sn(half, q),
      xi = sn(Math.sqrt(Math.max(0, (R - 0.75) ** 2 - zc * zc)), q);
    if (xi > 0) B.box(-xi, 0, z, xi, PLAZA_Y, z + q, 'plaza');
    if (xe > xi) {
      B.box(-xe, 0, z, -xi, PLAZA_Y + 0.03, z + q, 'brick', '#E3A989');
      B.box(xi, 0, z, xe, PLAZA_Y + 0.03, z + q, 'brick', '#E3A989');
    }
  }
  const ring = (r0: number, r1: number, y0: number, y1: number, tile: string, b = B) => {
    for (let z = -r1; z < r1; z += q) {
      const zc = z + q / 2;
      const xo = sn(Math.sqrt(Math.max(0, r1 * r1 - zc * zc)), q),
        xi = sn(Math.sqrt(Math.max(0, r0 * r0 - zc * zc)), q);
      if (!xo) continue;
      if (xi > 0) {
        b.box(-xo, y0, z, -xi, y1, z + q, tile);
        b.box(xi, y0, z, xo, y1, z + q, tile);
      } else b.box(-xo, y0, z, xo, y1, z + q, tile);
    }
  };
  ring(2.75, 3.25, 0, 0.75, 'brick');
  ring(0, 2.75, 0, 0.3, 'stone');
  ring(0, 2.75, 0.3, 0.55, 'water', WB);
  B.box(-0.5, 0, -0.5, 0.5, 1.875, 0.5, 'brick');
  ring(0.9, 1.4, 1.75, 2.125, 'brick');
  ring(0, 0.9, 1.75, 2.0, 'water', WB);
}

/* ============ districts ============ */
function districtPad(c: Ctx, B: Blocks, Free: Blocks, d: DistrictView, taken: Set<string>) {
  const { w, d: dp } = padSize(d);
  const tint = mix('#BFE59A', d.hue, 0.2);
  const x0 = d.x - w / 2,
    x1 = d.x + w / 2,
    z0 = d.z - dp / 2,
    z1 = d.z + dp / 2;
  // the lawn, its corners stepped in by a block
  B.box(x0 + 1, 0, z0, x1 - 1, PAD_Y, z1, 'turf', tint);
  B.box(x0, 0, z0 + 1, x0 + 1, PAD_Y, z1 - 1, 'turf', tint);
  B.box(x1 - 1, 0, z0 + 1, x1, PAD_Y, z1 - 1, 'turf', tint);
  // hedges on three sides; the front lane is open to the town
  const hedge = (a: number, b: number, e: number, f: number) => B.box(a, PAD_Y, b, e, PAD_Y + 0.875, f, 'hedge');
  hedge(x0 + 1, z0 + 0.25, x1 - 1, z0 + 1);
  hedge(x0 + 0.25, z0 + 1, x0 + 1, z1 - 4.25);
  hedge(x1 - 1, z0 + 1, x1 - 0.25, z1 - 4.25);
  const lz = laneZ(d);
  B.box(x0 + 0.5, 0, lz - 1.125, x1 - 0.5, LANE_Y, lz + 1.125, 'cobble', '#F3E9D6');
  // a stub out to the avenue (north) or the south street
  const toZ = d.z < 0 ? 0 : c.lay.southStreet,
    sx = d.z < 0 ? (d.x < 0 ? x1 - 3 : x0 + 3) : d.x;
  B.box(sx - 1.125, 0, Math.min(lz, toZ), sx + 1.125, ROAD_Y + 0.0001, Math.max(lz, toZ), 'cobble');
  towerBase(B, d);
  lotsOf(d).forEach((l, i) => {
    if (!taken.has(`${d.id}:${Math.round(l.x * 10)}`)) freeLot(c, B, Free, l.x, l.z, i);
  });
}

/** A free lot: a dashed outline on the turf and a "free lot" sign. */
function freeLot(c: Ctx, B: Blocks, Free: Blocks, x: number, z: number, i: number) {
  const hw = 4.5,
    hd = 6.5,
    cz = z - 0.2,
    y = PAD_Y + 0.02;
  for (let dx = -hw + 0.5; dx < hw - 0.5; dx += 1.5) {
    Free.box(x + dx, y, cz - hd, x + dx + 1, y + 0.02, cz - hd + 0.25, 'white', '#ffffff', { faces: ['py'] });
    Free.box(x + dx, y, cz + hd - 0.25, x + dx + 1, y + 0.02, cz + hd, 'white', '#ffffff', { faces: ['py'] });
  }
  for (let dz = -hd + 0.75; dz < hd - 0.5; dz += 1.5) {
    Free.box(x - hw, y, cz + dz, x - hw + 0.25, y + 0.02, cz + dz + 1, 'white', '#ffffff', { faces: ['py'] });
    Free.box(x + hw - 0.25, y, cz + dz, x + hw, y + 0.02, cz + dz + 1, 'white', '#ffffff', { faces: ['py'] });
  }
  for (const sx of [-1.25, 1.125]) B.box(x + sx, PAD_Y, z + 1.125, x + sx + 0.125, PAD_Y + 1.25, z + 1.25, 'darkwood');
  B.box(x - 1.5, PAD_Y + 0.75, z + 1.25, x + 1.5, PAD_Y + 1.875, z + 1.375, 'plank');
  const s = c.signs.sign(192, 64, 2, (g, w, h) => {
    g.fillStyle = '#F6E7C8';
    g.fillRect(0, 0, w, h);
    g.fillStyle = '#B98553';
    g.fillRect(0, 0, w, 2);
    g.fillRect(0, h - 2, w, 2);
    g.fillStyle = '#5A3E28';
    fitText(g, 'free lot', w / 2, h / 2 + 1, w - 10, 20);
  });
  if (s) B.box(x - 1.375, PAD_Y + 0.875, z + 1.375, x + 1.375, PAD_Y + 1.75, z + 1.39, 'sign', '#ffffff', { faces: ['pz'], rect: s.rect });
  void i;
}

/* ============ skyline towers: a floor per item in prod, a crane crate per item in review ============ */
const FLOOR_H = 0.625,
  FLOOR_W = 4.375;

interface Floor {
  x: number;
  y: number;
  z: number;
  isNew: boolean;
  hue: string;
}

function floorGeo(night: boolean) {
  const B = new Blocks();
  B.box(-FLOOR_W / 2, 0, -FLOOR_W / 2, FLOOR_W / 2, FLOOR_H - 0.0625, FLOOR_W / 2, { side: night ? 'facadeNight' : 'facade', top: 'brick' }, '#ffffff', { fit: true, glow: night ? 1 : 0, ao: 1 });
  B.box(-FLOOR_W / 2 - 0.0625, FLOOR_H - 0.0625, -FLOOR_W / 2 - 0.0625, FLOOR_W / 2 + 0.0625, FLOOR_H, FLOOR_W / 2 + 0.0625, 'brick', night ? '#5A6272' : '#ffffff', { ao: 1 });
  const g = B.geometry();
  const uv = g.attributes.uv as THREE.BufferAttribute,
    n = g.attributes.normal as THREE.BufferAttribute;
  // four window bays across each side
  for (let i = 0; i < uv.count; i++) if (Math.abs(n.getY(i)) < 0.5) uv.setX(i, uv.getX(i) * 4);
  return g;
}

/** A tower's lobby, which the layout fixes. */
function towerBase(B: Blocks, d: DistrictView) {
  const { x, z } = towerPos(d);
  B.box(x - 3, 0, z - 3, x + 3, 0.375, z + 3, 'brick', '#B9B1A2');
  B.box(x - 2.5, 0.375, z - 2.5, x + 2.5, 1.875, z + 2.5, 'brick');
  B.box(x - 1, 0.375, z + 2.5, x + 1, 1.5, z + 2.5625, 'glass', '#ffffff', { faces: ['pz'], fit: true });
}

/** A tower's floors: one per item in prod, the ones that landed overnight ribboned. */
function floorsOf(d: DistrictView): Floor[] {
  const { x, z } = towerPos(d),
    n = d.shipped;
  return Array.from({ length: n }, (_, k) => ({ x, z, y: 1.875 + k * FLOOR_H, isNew: k >= n - d.landed, hue: d.hue }));
}

/** A tower's roof on its floors, and the crane with a crate per item in review. */
function towerTop(B: Blocks, d: DistrictView) {
  const { x, z, side } = towerPos(d);
  const top = 1.875 + d.shipped * FLOOR_H;
  B.box(x - 2.375, top, z - 2.375, x + 2.375, top + 0.25, z + 2.375, 'brick', '#B9B1A2');
  if (d.review <= 0) return;
  // the crane: a lattice mast, a jib over the street, a counterweight, crates on the hook
  const mx = x - side * 1.5,
    mz = z - 1.5,
    mt = top + 0.25 + 4.75;
  B.box(mx - 0.1875, top + 0.25, mz - 0.1875, mx + 0.1875, mt, mz + 0.1875, 'metal', PAL.yellow);
  for (let k = 0; k < 5; k++) B.box(mx - 0.25, top + 0.6 + k * 0.9, mz - 0.25, mx + 0.25, top + 0.72 + k * 0.9, mz + 0.25, 'metal', '#E2A934');
  const jx0 = mx + side * 1.5,
    jx1 = mx - side * 6.0;
  B.box(Math.min(jx0, jx1), mt, mz - 0.15, Math.max(jx0, jx1), mt + 0.3, mz + 0.15, 'metal', PAL.yellow);
  B.box(jx0 - 0.5, mt - 0.375, mz - 0.375, jx0 + 0.5, mt + 0.375, mz + 0.375, 'iron');
  B.box(mx - 0.125, mt + 0.3, mz - 0.125, mx + 0.125, mt + 1.2, mz + 0.125, 'metal', PAL.yellow);
  const hx = mx - side * 4.6;
  B.box(hx - 0.03, mt - 1.25, mz - 0.03, hx + 0.03, mt, mz + 0.03, 'iron');
  for (let k = 0; k < Math.min(d.review, 8); k++) B.box(hx - 0.35, mt - 1.25 - (k + 1) * 0.56, mz - 0.35, hx + 0.35, mt - 1.25 - k * 0.56 - 0.06, mz + 0.35, 'crate', k % 2 ? '#7EA6E8' : '#EE8A8F', { fit: true });
}

/** Instances to spare, so a ship adds a floor without a new mesh. */
const FLOOR_ROOM = 64;

function towerFloors(c: Ctx, floors: Floor[]): Floors {
  const n = floors.length + FLOOR_ROOM;
  const day = new THREE.InstancedMesh(floorGeo(false), c.M.solidInstanced, n),
    night = new THREE.InstancedMesh(floorGeo(true), c.M.solidInstanced, n);
  const rb = new Blocks();
  rb.box(-FLOOR_W / 2 - 0.09, 0, -FLOOR_W / 2 - 0.09, FLOOR_W / 2 + 0.09, 0.125, FLOOR_W / 2 + 0.09, 'glow', '#ffffff', { glow: 1, ao: 1 });
  const ribbons = new THREE.InstancedMesh(rb.geometry(), c.M.solidInstanced, n);
  for (const im of [day, night, ribbons]) {
    im.castShadow = im.receiveShadow = true;
    im.raycast = () => {};
    c.world.add(im);
  }
  night.visible = false;
  const out = { day, night, ribbons };
  placeFloors(out, floors);
  return out;
}

/** Puts the floors where loom's counts say; false when they no longer fit the instances (the world is rebuilt). */
function placeFloors(f: Floors, floors: Floor[]): boolean {
  if (floors.length > f.day.instanceMatrix.count) return false;
  const m = new THREE.Matrix4();
  floors.forEach((x, i) => {
    m.makeTranslation(x.x, x.y, x.z);
    f.day.setMatrixAt(i, m);
    f.night.setMatrixAt(i, m);
  });
  const fresh = floors.filter((x) => x.isNew);
  fresh.forEach((x, i) => {
    f.ribbons.setMatrixAt(i, m.makeTranslation(x.x, x.y + 0.02, x.z));
    f.ribbons.setColorAt(i, new THREE.Color(x.hue).lerp(new THREE.Color('#ffffff'), 0.12));
  });
  f.day.count = f.night.count = floors.length;
  f.ribbons.count = fresh.length;
  for (const im of [f.day, f.night, f.ribbons]) {
    im.instanceMatrix.needsUpdate = true;
    if (im.instanceColor) im.instanceColor.needsUpdate = true;
    im.computeBoundingSphere();
  }
  return true;
}

/* ============ your house, on its terrace ============ */
function ownerHouse(c: Ctx, B: Blocks): { board: Slot | null; lamp: Mark } {
  const { x, z } = c.lay.places.owner,
    T = 1.0;
  B.box(x - 11, 0, z - 5.75, x + 11, T, z + 7.75, { top: 'plaza', side: 'brick' });
  for (let k = 0; k < 4; k++) B.box(x - 2.5, 0, z + 7.75, x + 2.5, (k + 1) * 0.25, z + 7.75 + (4 - k) * 0.5, { top: 'plaza', side: 'brick' });
  // a garden strip under the windows: grass, flowers, a low hedge
  for (const [a, b] of [[x - 10, x - 2.75], [x + 2.75, x + 10]]) {
    B.box(a, T, z + 4.5, b, T + 0.125, z + 7.0, 'grass');
    for (let k = a + 0.5; k < b - 0.4; k += 1.0) {
      const col = ['#E86A5C', '#F2C14E', '#F4A7C0', '#FFFFFF', '#9C7BE0'][Math.floor(Math.abs(k * 7)) % 5],
        o = (Math.floor(k) % 2) * 0.6;
      B.box(k, T + 0.125, z + 5.4 + o, k + 0.0625, T + 0.45, z + 5.46 + o, 'white', '#4F9641');
      B.box(k - 0.09, T + 0.42, z + 5.34 + o, k + 0.16, T + 0.6, z + 5.56 + o, 'white', col);
    }
    B.box(a, T + 0.125, z + 6.5, b, T + 0.625, z + 7.0, 'hedge');
  }
  // the house: two floors under a slate roof
  const hz = z - 1.25,
    X = 4.75,
    Z0 = hz - 3.25,
    Z1 = hz + 3.25,
    y0 = T + 0.375,
    y1 = y0 + 5.5;
  B.box(-X - 0.25 + x, T, Z0 - 0.25, X + 0.25 + x, y0, Z1 + 0.25, 'brick', '#C9BFAE');
  B.box(x - X, y0, Z0, x + X, y1, Z1, 'plaster');
  for (const sx of [-1, 1]) for (const sz of [Z0, Z1]) B.box(x + sx * X - 0.1875, y0, sz - 0.1875, x + sx * X + 0.1875, y1, sz + 0.1875, { side: 'bark', top: 'logTop' });
  B.box(x - X - 0.125, y0 + 2.625, Z0 - 0.125, x + X + 0.125, y0 + 2.875, Z1 + 0.125, 'darkwood');
  B.box(x - X - 0.125, y1 - 0.25, Z0 - 0.125, x + X + 0.125, y1, Z1 + 0.125, 'darkwood');
  for (let k = 0; k < 7; k++) {
    const y = y1 + k * 0.5,
      hd = 3.625 - k * 0.5;
    B.box(x - X - 0.25, y, hz - hd, x + X + 0.25, y + 0.5, hz + hd, { top: 'slate', pz: 'slate', nz: 'slate', px: 'plaster', nx: 'plaster', bottom: 'darkwood' }, '#ffffff', { colors: { px: '#F1E4CC', nx: '#F1E4CC' } });
    for (const sx of [-1, 1]) B.box(x + sx * (X + 0.25) - (sx < 0 ? 0.1875 : 0), y + 0.375, hz - hd - 0.0625, x + sx * (X + 0.25) + (sx > 0 ? 0.1875 : 0), y + 0.5625, hz + hd + 0.0625, 'slate', '#C9D2DE');
  }
  B.box(x - X - 0.5, y1 + 3.5, hz - 0.25, x + X + 0.5, y1 + 3.75, hz + 0.25, 'slate', '#9AA4B4');
  B.box(x + 2.5 - 0.375, y1 + 1.5, hz - 1.75, x + 2.5 + 0.375, y1 + 4.5, hz - 1.0, 'brick', '#B9876A');
  const fz = Z1;
  B.box(x - 0.75, y0 - 0.0625, fz, x + 0.75, y0 + 2.25, fz + 0.0625, 'darkwood');
  B.box(x - 0.625, y0, fz + 0.0625, x + 0.625, y0 + 2.125, fz + 0.125, { pz: 'door', side: 'darkwood' }, '#ffffff', { fit: true });
  for (const wy of [y0 + 1.375, y0 + 4.0])
    for (const wx of [-3, 3]) {
      B.box(x + wx - 0.6875, wy - 0.6875, fz, x + wx + 0.6875, wy + 0.6875, fz + 0.0625, 'darkwood');
      c.ownerWins.push(B.mark(() => B.box(x + wx - 0.625, wy - 0.625, fz + 0.0625, x + wx + 0.625, wy + 0.625, fz + 0.125, 'window', '#ffffff', { faces: ['pz'], fit: true })));
      B.box(x + wx - 0.75, wy - 0.9375, fz, x + wx + 0.75, wy - 0.6875, fz + 0.3125, 'darkwood');
    }
  for (const sx of [-1, 1])
    for (const wz of [hz - 1.25, hz + 1.25])
      c.ownerWins.push(B.mark(() => B.box(x + sx * X + (sx > 0 ? 0.0625 : -0.125), y0 + 2.5, wz - 0.5, x + sx * X + (sx > 0 ? 0.125 : -0.0625), y0 + 3.5, wz + 0.5, 'window', '#ffffff', { faces: [sx > 0 ? 'px' : 'nx'], fit: true })));
  // the board by the door: how many need you, redrawn when loom's count changes
  B.box(x + 2.375, T, fz + 1.0, x + 2.5, T + 1.75, fz + 1.125, 'iron');
  B.box(x + 2.5, T + 1.5, fz + 0.9375, x + 5.5, T + 3.125, fz + 1.0625, 'iron');
  const board = c.signs.shelves.take(256, 128);
  if (board) B.box(x + 2.625, T + 1.625, fz + 1.0625, x + 5.375, T + 3.0, fz + 1.075, 'sign', '#ffffff', { faces: ['pz'], rect: board.rect });
  const lamp = B.mark(() => B.box(x - 1.25, y0 + 2.0, fz + 0.0625, x - 0.875, y0 + 2.5, fz + 0.4375, 'lantern', '#ffffff', { fit: true }));
  return { board, lamp };
}

export function drawOwnerBoard(signs: SignSheet, s: Slot, n: number) {
  signs.paint(s, 2, (g, w, h) => {
    g.fillStyle = '#17191F';
    g.fillRect(0, 0, w, h);
    g.fillStyle = '#FF9A3D';
    g.font = FONT(44);
    g.textBaseline = 'middle';
    g.textAlign = 'left';
    g.fillText(String(n), 8, h / 2 + 2);
    const nw = g.measureText(String(n)).width;
    g.fillStyle = '#FFE2C4';
    g.font = FONT(18, 800);
    g.fillText('need', 16 + nw, h / 2 - 9);
    g.fillText('you', 16 + nw, h / 2 + 12);
  });
}

/* ============ the town hall, the boards, the water tower ============ */
const LAW_COLS = ['#4A80DD', '#2FA7A0', '#C9A13B', '#8C67D6'];

function townHall(c: Ctx, B: Blocks) {
  const { x, z } = c.lay.places.hall;
  for (let k = 0; k < 3; k++) B.box(x - 6.5 + k * 0.375, k * 0.25, z - 4.25 + k * 0.25, x + 6.5 - k * 0.375, (k + 1) * 0.25, z + 5.0 - k * 0.375, 'brick', '#E7E0D2');
  const zf = z + 2.5;
  B.box(x - 5, 0.75, z - 3.5, x + 5, 5.0, zf, 'brick');
  for (let i = 0; i < 6; i++) {
    const cx = x - 4.5 + i * 1.8;
    B.box(cx - 0.3125, 0.75, zf + 0.5, cx + 0.3125, 5.0, zf + 1.125, { side: 'plaster', top: 'brick' });
    B.box(cx - 0.4375, 0.75, zf + 0.375, cx + 0.4375, 1.0, zf + 1.25, 'brick', '#D9D1C2');
    B.box(cx - 0.4375, 4.75, zf + 0.375, cx + 0.4375, 5.0, zf + 1.25, 'brick', '#D9D1C2');
  }
  B.box(x - 5.5, 5.0, z - 4.0, x + 5.5, 5.5, zf + 1.375, 'brick', '#D9D1C2');
  for (let k = 0; k < 5; k++) B.box(x - 5.25 + k * 1.05, 5.5 + k * 0.375, zf + 0.75, x + 5.25 - k * 1.05, 5.875 + k * 0.375, zf + 1.25, 'brick', '#ECE6DA');
  B.box(x - 4.75, 5.5, z - 3.25, x + 4.75, 7.0, zf + 0.75, 'brick', '#C8CFD8');
  for (let k = 0; k < 4; k++) {
    const hd = 3.25 - k * 0.75;
    B.box(x - 5.0, 7.0 + k * 0.4, z - 0.25 - hd, x + 5.0, 7.4 + k * 0.4, z - 0.25 + hd, 'roof', '#7DBBA4');
  }
  // the clock tower and its spire
  B.box(x - 1.125, 7.0, z - 1.375, x + 1.125, 11.25, z + 0.875, 'plaster');
  B.box(x - 0.75, 9.25, z + 0.875, x + 0.75, 10.75, z + 0.9375, 'clock', '#ffffff', { faces: ['pz'], fit: true });
  for (let k = 0; k < 4; k++) B.box(x - 1.375 + k * 0.3125, 11.25 + k * 0.5, z - 1.625 + k * 0.3125, x + 1.375 - k * 0.3125, 11.75 + k * 0.5, z + 1.125 - k * 0.3125, 'roof', '#7DBBA4');
  B.box(x - 0.0625, 13.25, z - 0.3125, x + 0.0625, 14.0, z - 0.1875, 'gold');
  B.box(x - 0.875, 0.75, zf, x + 0.875, 3.5, zf + 0.0625, { pz: 'door', side: 'darkwood' }, '#ffffff', { fit: true });
}

/** A cloth banner per standing law, as many as loom counts (five fit between the hall's columns). */
function hallBanners(lay: TownLayout, B: Blocks, laws: number) {
  const { x, z } = lay.places.hall;
  const zf = z + 2.5;
  for (let i = 0; i < Math.min(laws, 5); i++) {
    const bx = x - 3.6 + i * 1.8,
      col = LAW_COLS[i % 4];
    B.box(bx - 0.4375, 4.75, zf + 1.125, bx + 0.4375, 4.875, zf + 1.25, 'darkwood');
    B.box(bx - 0.375, 2.5, zf + 1.25, bx + 0.375, 4.75, zf + 1.28, 'cloth', col, { faces: ['pz'] });
    B.box(bx - 0.375, 4.5, zf + 1.28, bx + 0.375, 4.6, zf + 1.29, 'glow', '#FFE8A0', { faces: ['pz'] });
  }
}

function everyoneBoard(c: Ctx, B: Blocks): Slot | null {
  const { x, z } = c.lay.places.board;
  for (const sx of [-1.9, 1.9]) B.box(x + sx - 0.125, 0, z - 0.125, x + sx + 0.125, 3.0, z + 0.125, 'iron');
  B.box(x - 2.25, 1.375, z - 0.125, x + 2.25, 3.75, z + 0.125, 'iron');
  const s = c.signs.shelves.take(512, 256);
  if (s) B.box(x - 2.125, 1.5, z + 0.125, x + 2.125, 3.625, z + 0.14, 'sign', '#ffffff', { faces: ['pz'], rect: s.rect });
  B.box(x - 2.375, 3.75, z - 0.25, x + 2.375, 3.9375, z + 0.25, 'darkwood');
  return s;
}

export function drawEveryone(signs: SignSheet, s: Slot, msg?: { from: string; text: string; at: string }) {
  signs.paint(s, 2, (g, w, h) => {
    g.fillStyle = '#13202B';
    g.fillRect(0, 0, w, h);
    g.textBaseline = 'middle';
    g.textAlign = 'left';
    g.fillStyle = '#5AC8D8';
    g.font = FONT(15);
    g.fillText('EVERYONE', 10, 16);
    g.fillRect(10, 27, w - 20, 1);
    if (!msg) return;
    g.fillStyle = '#8FA4B3';
    g.font = FONT(12, 700);
    g.fillText(`${msg.from} · ${when(msg.at)}`, 100, 16);
    g.fillStyle = '#FFFFFF';
    g.font = FONT(15, 700);
    wrap(g, msg.text, w - 20)
      .slice(0, 5)
      .forEach((l, i) => g.fillText(l, 10, 46 + i * 19));
  });
}

function ideaBoard(c: Ctx, B: Blocks) {
  const { x, z } = c.lay.places.ideas;
  for (const sx of [-1.75, 1.625]) B.box(x + sx, 0, z - 0.125, x + sx + 0.125, 2.75, z, 'darkwood');
  B.box(x - 1.9375, 1.25, z - 0.125, x + 1.9375, 3.5, z + 0.0625, 'plank');
  B.box(x - 1.75, 1.4375, z + 0.0625, x + 1.75, 3.3125, z + 0.125, 'cork');
}

function waterTower(c: Ctx, B: Blocks, GB: Blocks): THREE.Mesh {
  const { x, z } = c.lay.places.waterTower;
  const corners: [number, number][] = [[-1, -1], [1, -1], [-1, 1], [1, 1]];
  for (const [sx, sz] of corners) B.box(x + sx * 1.375 - 0.1875, 0, z + sz * 1.375 - 0.1875, x + sx * 1.375 + 0.1875, 6.75, z + sz * 1.375 + 0.1875, { side: 'bark', top: 'logTop' });
  for (const y of [2.25, 4.5]) {
    B.box(x - 1.375, y, z + 1.3, x + 1.375, y + 0.1875, z + 1.45, 'darkwood');
    B.box(x - 1.375, y, z - 1.45, x + 1.375, y + 0.1875, z - 1.3, 'darkwood');
    B.box(x + 1.3, y, z - 1.375, x + 1.45, y + 0.1875, z + 1.375, 'darkwood');
    B.box(x - 1.45, y, z - 1.375, x - 1.3, y + 0.1875, z + 1.375, 'darkwood');
  }
  B.box(x - 2.0, 6.75, z - 2.0, x + 2.0, 7.0, z + 2.0, 'plank');
  // the tank: glass walls so the level shows, oak posts at the corners
  GB.box(x - 1.75, 7.0, z - 1.75, x + 1.75, 11.0, z + 1.75, 'glass', '#ffffff', { skip: ['py', 'ny'] });
  for (const [sx, sz] of corners) B.box(x + sx * 1.75 - 0.1875, 7.0, z + sz * 1.75 - 0.1875, x + sx * 1.75 + 0.1875, 11.0, z + sz * 1.75 + 0.1875, { side: 'bark', top: 'logTop' });
  B.box(x - 1.9375, 10.875, z - 1.9375, x + 1.9375, 11.125, z + 1.9375, 'metal');
  for (let k = 0; k < 4; k++) B.box(x - 2.125 + k * 0.5, 11.125 + k * 0.4375, z - 2.125 + k * 0.5, x + 2.125 - k * 0.5, 11.5625 + k * 0.4375, z + 2.125 - k * 0.5, 'roof', '#C2574A');
  // red where builders stop (2 GB), yellow where they may start (5 GB), on a 0 to 30 GB scale
  for (const [gb, col] of [[2, '#FF5A4E'], [5, '#FFD24A']] as const) {
    const y = 7.0 + (gb / 30) * 4;
    for (const [a, b, e, f] of [[-1.8125, -1.8125, 1.8125, -1.75], [-1.8125, 1.75, 1.8125, 1.8125], [-1.8125, -1.75, -1.75, 1.75], [1.75, -1.75, 1.8125, 1.75]]) B.box(x + a, y - 0.06, z + b, x + e, y + 0.06, z + f, 'glow', col, { glow: 1 });
  }
  const wb = new Blocks();
  wb.box(-1.6875, 0, -1.6875, 1.6875, 1, 1.6875, 'water', '#ffffff', { ao: 1 });
  const water = new THREE.Mesh(wb.geometry(), c.M.solid);
  water.position.set(x, 7.0, z);
  water.raycast = () => {};
  c.world.add(water);
  return water;
}

/** The water block's height is free disk against 30 GB. */
/** The tank at `fill` (0 to 1, from `tankLevel`). */
export function setTank(tank: THREE.Mesh, fill: number) {
  tank.scale.y = fill * 3.9;
}

/* ============ the yard, memory lane, the park ============ */
function yard(c: Ctx, B: Blocks) {
  const { x, z, w, d } = c.lay.places.yard;
  B.box(x - w / 2, 0, z - d / 2, x + w / 2, 0.0625, z + d / 2, 'sand');
  const fence = '#F5F1E8';
  for (let k = 0; k <= w; k++)
    for (const pz of [z - d / 2, z + d / 2]) {
      const px = x - w / 2 + k;
      if (Math.abs(px - (x - 3)) < 1.6 && pz < z) continue;
      B.box(px - 0.0625, 0, pz - 0.0625, px + 0.0625, 0.9375, pz + 0.0625, 'plank', fence);
    }
  for (let k = 1; k < d; k++) for (const px of [x - w / 2, x + w / 2]) B.box(px - 0.0625, 0, z - d / 2 + k - 0.0625, px + 0.0625, 0.9375, z - d / 2 + k + 0.0625, 'plank', fence);
  for (const ry of [0.375, 0.75]) {
    B.box(x - w / 2, ry, z + d / 2 - 0.03, x + w / 2, ry + 0.09, z + d / 2 + 0.03, 'plank', fence);
    B.box(x - w / 2, ry, z - d / 2 - 0.03, x - 4.6, ry + 0.09, z - d / 2 + 0.03, 'plank', fence);
    B.box(x - 1.4, ry, z - d / 2 - 0.03, x + w / 2, ry + 0.09, z - d / 2 + 0.03, 'plank', fence);
    for (const px of [x - w / 2, x + w / 2]) B.box(px - 0.03, ry, z - d / 2, px + 0.03, ry + 0.09, z + d / 2, 'plank', fence);
  }
  for (const [cx, cz] of [[-5, -5], [5.5, 5], [-4.5, 5.5], [0.5, 4.5]]) cone(B, x + cx, z + cz, true);
  B.box(x + 3.75, 0.0625, z + 2.0, x + 5.25, 0.875, z + 3.0, 'crate', '#E3C49A', { fit: true });
  B.box(x + 4.0, 0.875, z + 2.25, x + 5.0, 1.5, z + 2.875, 'crate', '#E3C49A', { fit: true });
}

/** A shed and a flag per experiment loom counts, three at most. */
function yardSheds(lay: TownLayout, B: Blocks, experiments: number) {
  const { x, z } = lay.places.yard;
  const sheds = [{ dx: -2.8, dz: 1.5, c: '#E15D6A' }, { dx: 3.0, dz: -1.5, c: '#4A80DD' }, { dx: -3.2, dz: -4.0, c: '#2FA7A0' }];
  for (const e of sheds.slice(0, Math.min(experiments, 3))) {
    const sx = x + e.dx,
      sz = z + e.dz;
    B.box(sx - 1.25, 0.0625, sz - 1.125, sx + 1.25, 2.0, sz + 1.125, 'plank', mix(e.c, '#ffffff', 0.15));
    for (let k = 0; k < 3; k++) B.box(sx - 1.4375, 2.0 + k * 0.375, sz - 1.375 + k * 0.4375, sx + 1.4375, 2.375 + k * 0.375, sz + 1.375 - k * 0.4375, 'roof');
    B.box(sx - 0.4375, 0.0625, sz + 1.125, sx + 0.4375, 1.5, sz + 1.1875, 'iron');
    B.box(sx + 1.0, 2.0, sz + 0.75, sx + 1.125, 4.5, sz + 0.875, 'white', '#F5F1E8');
    B.box(sx + 1.125, 3.875, sz + 0.78, sx + 2.0, 4.4375, sz + 0.845, 'cloth', e.c);
  }
}

/** Memory lane holds this many plaques; the rest are in the plaques list. */
export const LANE_PLAQUES = 10;

const PLAQUE_W = 256,
  PLAQUE_H = 160;

/** The sign slot that holds `pl`: kept while it is shown; a new plaque takes a slot no shown plaque holds, and
 *  only that slot is painted. */
function laneSlot(w: VoxelWorld, signs: SignSheet, pl: PlaqueView, shown: PlaqueView[]): Slot | null {
  const key = JSON.stringify(pl);
  let i = w.laneHolds.indexOf(key);
  if (i < 0) {
    const kept = new Set(shown.map((p) => JSON.stringify(p)));
    i = w.laneHolds.findIndex((h) => h === null || !kept.has(h));
    if (i < 0 || !w.laneSlots[i]) return null;
    w.laneHolds[i] = key;
    signs.paint(w.laneSlots[i]!, 2, (g, sw, sh) => paintPlaque(g, sw, sh, pl));
  }
  return w.laneSlots[i];
}

/** A plaque's face: its name, its role and session, its dates and what it built. */
function paintPlaque(g: CanvasRenderingContext2D, w: number, h: number, pl: PlaqueView) {
  g.fillStyle = '#8A8276';
  g.fillRect(0, 0, w, h);
  g.fillStyle = '#7A7266';
  g.fillRect(0, h - 6, w, 6);
  g.fillStyle = '#E9DDBE';
  g.fillRect(4, 4, w - 8, 1);
  g.fillRect(4, h - 10, w - 8, 1);
  g.fillRect(4, 4, 1, h - 13);
  g.fillRect(w - 5, 4, 1, h - 13);
  g.fillStyle = '#FFF4DA';
  fitText(g, pl.name, w / 2, 19, w - 16, 20, 800);
  g.fillStyle = '#F2E6C9';
  fitText(g, `${pl.role}${pl.of ? ` · ${pl.of}` : ''}`, w / 2, 39, w - 16, 11, 700);
  fitText(g, `${day(pl.from)} – ${day(pl.to)}`, w / 2, 52, w - 16, 10, 600);
  fitText(g, pl.built, w / 2, 66, w - 14, 10, 700);
}

/** Memory lane's plaques, newest first, each on the sign slot that holds it. */
function lanePlaques(lay: TownLayout, slotFor: (pl: PlaqueView) => Slot | null, B: Blocks, lamps: Lamp[], plaques: PlaqueView[]) {
  const z = lay.places.memory.z;
  const shown = plaques.slice(0, LANE_PLAQUES);
  shown.forEach((pl, i) => {
    const px = -((shown.length - 1) * 3) + i * 6,
      pz = z - 0.4;
    B.box(px - 1.25, 0, pz - 0.75, px + 1.25, 0.5, pz + 0.75, 'brick', '#B8B0A2');
    const s = slotFor(pl);
    B.box(px - 1.125, 0.5, pz - 0.0625, px + 1.125, 2.0, pz + 0.1875, 'brick', '#9C9488');
    if (s) B.box(px - 1.0625, 0.5625, pz + 0.1875, px + 1.0625, 1.9375, pz + 0.2, 'sign', '#ffffff', { faces: ['pz'], rect: s.rect });
    B.box(px - 1.25, 2.0, pz - 0.125, px + 1.25, 2.1875, pz + 0.25, 'brick', '#B8B0A2');
    B.box(px - 1.0, 0.5, pz - 0.6, px - 0.5, 0.875, pz - 0.15, 'blossom');
    B.box(px + 0.65, 0.5, pz + 0.3, px + 0.8125, 0.75, pz + 0.4625, 'white', '#FFF8EA');
    const flame = B.mark(() => B.box(px + 0.6875, 0.75, pz + 0.34, px + 0.775, 0.875, pz + 0.425, 'glow', '#FFD27A', { glow: 0 }));
    lamps.push({ bulb: flame, small: true, x: px + 0.73, z: pz + 0.38 });
  });
}

function memoryLane(c: Ctx, B: Blocks) {
  const z = c.lay.places.memory.z;
  B.box(-33, 0, z - 0.2, 33, 0.0625, z + 3.4, 'path');
  B.box(-1.5, 0, c.lay.southStreet + 0.9, 1.5, 0.0625, z - 0.2, 'path');
  // fallen petals under the blossoms
  const pr = rng(321);
  for (let i = 0; i < 160; i++) {
    const px = sn(-26 + pr() * 52, 0.125),
      pz = sn(z - 5 + pr() * 6.5, 0.125);
    B.box(px, 0.0625, pz, px + 0.125, 0.07, pz + 0.125, 'white', ['#F7B9CC', '#FBD3DF', '#EE9DB7'][i % 3], { faces: ['py'] });
  }
  for (let i = 0; i < 9; i++) roundTree(B, -24 + i * 6, z - 3.2 - (i % 2) * 0.8, 0.85 + (i % 3) * 0.1, rng(400 + i), 'blossom', 3.0);
}

function park(B: Blocks) {
  B.box(7.5, 0, -22.5, 9.5, 0.0625, -7.5, 'path');
  for (const [x, z] of [[6, -12], [10, -18]]) {
    B.box(x - 0.3, 0.4, z - 0.9, x + 0.3, 0.5, z + 0.9, 'plank');
    B.box(x - 0.35, 0.5, z - 0.9, x - 0.25, 0.95, z + 0.9, 'plank');
    for (const sz of [-0.75, 0.75]) B.box(x - 0.3, 0, z + sz - 0.06, x + 0.3, 0.4, z + sz + 0.06, 'iron');
  }
}

/* ============ small kits ============ */
export function cone(B: Blocks, x: number, z: number, base: boolean) {
  if (base) B.box(x - 0.3125, 0, z - 0.3125, x + 0.3125, 0.125, z + 0.3125, 'white', '#F5F1E8');
  B.box(x - 0.25, 0.125, z - 0.25, x + 0.25, 0.375, z + 0.25, 'cone', '#ffffff', { fit: true });
  B.box(x - 0.1875, 0.375, z - 0.1875, x + 0.1875, 0.625, z + 0.1875, 'white');
  B.box(x - 0.125, 0.625, z - 0.125, x + 0.125, 0.875, z + 0.125, 'cone', '#ffffff', { fit: true });
}

function roundTree(B: Blocks, x: number, z: number, s: number, r: () => number, kind = 'leaf', trunk = 1.75) {
  x = sn(x);
  z = sn(z);
  const th = sn(trunk * s),
    cw = Math.max(1.5, sn(2.5 * s, 0.5)),
    tone = kind === 'leaf' ? ['#E4F2C9', '#FFFFFF', '#D2E8C0'][Math.floor(r() * 3)] : '#ffffff';
  B.box(x - 0.25, 0, z - 0.25, x + 0.25, th + 0.5, z + 0.25, { side: 'bark', top: 'logTop' });
  const y = th,
    h1 = sn(1.0 * s),
    h2 = sn(0.75 * s);
  B.box(x - cw / 2, y, z - cw / 2, x + cw / 2, y + h1, z + cw / 2, kind, tone);
  B.box(x - cw / 2 - 0.5, y + 0.25, z - cw / 2 + 0.5, x + cw / 2 + 0.5, y + h1 - 0.25, z + cw / 2 - 0.5, kind, tone);
  B.box(x - cw / 2 + 0.5, y + 0.25, z - cw / 2 - 0.5, x + cw / 2 - 0.5, y + h1 - 0.25, z + cw / 2 + 0.5, kind, tone);
  B.box(x - cw / 2 + 0.5, y + h1, z - cw / 2 + 0.5, x + cw / 2 - 0.5, y + h1 + h2, z + cw / 2 - 0.5, kind, tone);
  // a lump or two so no two crowns are the same
  for (let k = 0; k < 2; k++) {
    const ax = sn((r() - 0.5) * cw * 0.6),
      az = sn((r() - 0.5) * cw * 0.6);
    B.box(x + ax - 0.375, y + h1 + h2 - 0.25, z + az - 0.375, x + ax + 0.375, y + h1 + h2 + 0.25, z + az + 0.375, kind, tone);
  }
}

function pineTree(B: Blocks, x: number, z: number, s: number) {
  x = sn(x);
  z = sn(z);
  B.box(x - 0.25, 0, z - 0.25, x + 0.25, 1.25 * s, z + 0.25, { side: 'bark', top: 'logTop' });
  let y = sn(1.0 * s);
  for (const w of [2.75, 2.25, 1.75, 1.25, 0.75]) {
    const ww = sn(w * s),
      hh = sn(0.75 * s);
    B.box(x - ww / 2, y, z - ww / 2, x + ww / 2, y + hh, z + ww / 2, 'pine');
    y += hh;
  }
  B.box(x - 0.125, y, z - 0.125, x + 0.125, y + 0.375, z + 0.125, 'pine');
}

function trees(c: Ctx, B: Blocks, districts: DistrictView[]) {
  const { lay } = c,
    cz = islandCentreZ(lay);
  const towers = districts.map((d) => towerPos(d));
  const free = (x: number, z: number, m = 1.6) => isFree(lay.taken, x, z, m) && !towers.some((t) => Math.abs(t.x - x) < 4 + m && Math.abs(t.z - z) < 4 + m);
  const r = rng(77),
    list: { x: number; z: number; s: number; pine: boolean }[] = [];
  const rx = lay.halfW - 4,
    rz = lay.halfD - 4;
  for (let i = 0; i < 2400 && list.length < 170; i++) {
    const x = (r() - 0.5) * 2 * rx,
      z = cz + (r() - 0.5) * 2 * rz;
    const ex = Math.abs(x) / rx,
      ez = Math.abs(z - cz) / rz;
    if (ex > 0.97 || ez > 0.96 || (ex > 0.85 && ez > 0.8)) continue;
    if (!free(x, z) || list.some((t) => Math.hypot(t.x - x, t.z - z) < 2.6)) continue;
    list.push({ x, z, s: 0.75 + r() * 0.55, pine: r() < 0.35 });
  }
  for (const [x, z] of [[6, -16], [11, -12], [7.5, -20], [12, -21], [5.5, -9.5]]) list.push({ x, z, s: 1.05, pine: false });
  const tr = rng(91);
  for (const t of list) (t.pine ? pineTree(B, t.x, t.z, t.s) : roundTree(B, t.x, t.z, t.s, tr));
  // wildflowers in the meadow, never on a road or a lot
  const fr = rng(5);
  for (let i = 0, n = 0; i < 3000 && n < 260; i++) {
    const x = sn((fr() - 0.5) * 2 * (lay.halfW - 5)),
      z = sn(cz + (fr() - 0.5) * 2 * (lay.halfD - 5));
    if (!free(x, z, 0.6) || !inRR(x, z - cz, lay.halfW * 2 - 4, lay.halfD * 2 - 4, 14)) continue;
    const col = ['#F2C14E', '#FFFFFF', '#E86A5C', '#9C7BE0', '#F4A7C0'][Math.floor(fr() * 5)];
    n++;
    if (fr() < 0.45) B.box(x, 0, z, x + 0.125, 0.25, z + 0.125, 'grass', '#D9F0B0');
    else {
      B.box(x + 0.03, 0, z + 0.03, x + 0.09, 0.25, z + 0.09, 'white', '#4F9641');
      B.box(x - 0.03, 0.22, z - 0.03, x + 0.155, 0.34, z + 0.155, 'white', col);
    }
  }
}

function lamps(c: Ctx, B: Blocks): THREE.Mesh {
  const { lay } = c,
    reach = lay.halfW - 12,
    spots: [number, number][] = [];
  for (let x = -reach; x <= reach; x += 12.5) if (Math.abs(x) > 12) spots.push([x, -3.3], [x + 6, 3.3]);
  for (let z = -22; z <= lay.southStreet - 2; z += 11) if (Math.abs(z) > 12) spots.push([-3.3, z], [3.3, z + 5]);
  for (let x = -reach + 5; x <= reach - 5; x += 15) spots.push([x, lay.southStreet + 2.6]);
  const pools = new Blocks();
  for (const [x0, z0] of spots) {
    const x = sn(x0, 0.125),
      z = sn(z0, 0.125);
    B.box(x - 0.25, 0, z - 0.25, x + 0.25, 0.25, z + 0.25, 'brick', '#9C9488');
    B.box(x - 0.09, 0.25, z - 0.09, x + 0.09, 3.125, z + 0.09, 'iron');
    B.box(x - 0.3125, 3.125, z - 0.3125, x + 0.3125, 3.1875, z + 0.3125, 'iron');
    const bulb = B.mark(() => B.box(x - 0.25, 3.1875, z - 0.25, x + 0.25, 3.75, z + 0.25, 'lantern', '#ffffff', { fit: true, skip: ['py', 'ny'] }));
    B.box(x - 0.375, 3.75, z - 0.375, x + 0.375, 3.875, z + 0.375, 'iron');
    B.box(x - 0.1875, 3.875, z - 0.1875, x + 0.1875, 4.0, z + 0.1875, 'iron');
    // a stepped pool of lamplight on the ground, three rings from bright to faint
    for (const [r, col] of [[3.5, '#3A2412'], [2.5, '#5A3A1C'], [1.5, '#8A5A2A']] as const) pools.box(x - r, 0.2, z - r, x + r, 0.2 + 0.001, z + r, 'white', col, { faces: ['py'] });
    c.lamps.push({ bulb, small: false, x, z });
  }
  const mat = new THREE.MeshBasicMaterial({ vertexColors: true, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false, toneMapped: false });
  const m = new THREE.Mesh(pools.geometry(), mat);
  m.visible = false;
  m.raycast = () => {};
  m.renderOrder = 2;
  c.world.add(m);
  return m;
}

function jet(c: Ctx): THREE.Mesh {
  const b = new Blocks();
  b.box(-0.1875, 0, -0.1875, 0.1875, 1, 0.1875, 'water', '#DFF4FA', { ao: 1 });
  b.box(-0.375, 0.7, -0.375, 0.375, 1, 0.375, 'water', '#ffffff', { ao: 1 });
  const m = new THREE.Mesh(b.geometry(), c.M.water);
  m.position.set(0, 2.0, 0);
  m.raycast = () => {};
  c.world.add(m);
  return m;
}

/** The whole static town for loom's districts, plaques and counts. */
export function buildWorld(M: VoxelMaterials, sea: THREE.Material, signs: SignSheet, lay: TownLayout, districts: DistrictView[], plaques: PlaqueView[], homesAt: ResidentView[], summary: Summary): VoxelWorld {
  signs.resetShelves();
  const world = new THREE.Group();
  const c: Ctx = { M, signs, lay, world, lamps: [], ownerWins: [] };
  const B = new Blocks(CHUNK),
    WB = new Blocks(),
    GB = new Blocks(),
    Free = new Blocks();
  terrain(c, B);
  roads(c, B);
  plaza(B, WB);
  const taken = new Set(homesAt.map((r) => `${r.district}:${Math.round(r.lot!.x * 10)}`));
  for (const d of districts) districtPad(c, B, Free, d, taken);
  const owner = ownerHouse(c, B);
  townHall(c, B);
  const everyone = everyoneBoard(c, B);
  ideaBoard(c, B);
  const tank = waterTower(c, B, GB);
  yard(c, B);
  memoryLane(c, B);
  // the lane's plaque signs keep their slots, so a new plaque repaints one instead of taking more of the sheet
  const laneSlots = Array.from({ length: LANE_PLAQUES }, () => signs.shelves.take(PLAQUE_W, PLAQUE_H));
  park(B);
  const pools = lamps(c, B);
  trees(c, B, districts);
  const chunks = [...B.build(world, M.solid), ...WB.build(world, M.water, { cast: false }), ...GB.build(world, M.glass, { cast: false })];
  // the static chunks never change after this, except the marked ranges (windows, lamps), which keep their copy
  for (const m of chunks) if (!m.geometry.userData.marked) releaseAfterUpload(m.geometry);
  const cz = islandCentreZ(lay),
    size = 2 * Math.max(lay.halfW + 22, lay.halfD + 22);
  const seaMesh = makeSea(sea, cz);
  world.add(seaMesh);
  if (Free.vertices) {
    const outline = new THREE.Mesh(Free.geometry(), new THREE.MeshBasicMaterial({ color: '#ffffff', transparent: true, opacity: 0.55, depthWrite: false }));
    outline.raycast = () => {};
    world.add(outline);
  }
  const w: VoxelWorld = {
    group: world, parts: new Map(), laneSlots, laneHolds: laneSlots.map(() => null), lit: { night: false, storm: false }, chunks, sea: seaMesh, field: { x0: -size / 2, z0: cz - size / 2, size },
    lamps: c.lamps, ownerWins: c.ownerWins, ownerLamp: owner.lamp, pools, floors: towerFloors(c, districts.flatMap(floorsOf)), tank, jet: jet(c), ownerBoard: owner.board, everyone, shown: {},
  };
  showCounts(w, M, signs, lay, districts, plaques, summary);
  return w;
}

/** Brings the count-shaped parts to loom's numbers, rebuilding only those whose count moved: what changed. A tower
 *  that outgrew its spare floors is the caller's (`floorsFit`), which builds the world again. */
export function showCounts(w: VoxelWorld, M: VoxelMaterials, signs: SignSheet, lay: TownLayout, districts: DistrictView[], plaques: PlaqueView[], summary: Summary): { parts: boolean; floors: boolean } {
  let changed = false,
    floorsMoved = false;
  const part = (name: string, key: string, draw: (B: Blocks, lamps: Lamp[]) => void) => {
    const had = w.parts.get(name);
    if (had?.key === key) return;
    if (had) dropPart(had);
    const B = new Blocks(),
      lamps: Lamp[] = [];
    draw(B, lamps);
    // parts stay out of the light field (a roof, a crane, banners: too small to shade the ground), so a count
    // change bakes nothing; their geometry leaves the CPU once uploaded
    const meshes = B.build(w.group, M.solid);
    for (const m of meshes) if (!m.geometry.userData.marked) releaseAfterUpload(m.geometry);
    w.parts.set(name, { key, meshes, lamps });
    lightLamps(lamps, w.lit.night, w.lit.storm);
    changed = true;
  };
  const live = new Set<string>();
  for (const d of districts) {
    live.add(`tower:${d.id}`);
    part(`tower:${d.id}`, `${d.shipped}|${d.review}`, (B) => towerTop(B, d));
  }
  for (const [name, p] of w.parts) if (name.startsWith('tower:') && !live.has(name)) (dropPart(p), w.parts.delete(name), (changed = true));
  part('banners', String(summary.laws), (B) => hallBanners(lay, B, summary.laws));
  part('sheds', String(summary.yard), (B) => yardSheds(lay, B, summary.yard));
  const shown = plaques.slice(0, LANE_PLAQUES);
  part('plaques', JSON.stringify(shown), (B, lamps) => lanePlaques(lay, (pl) => laneSlot(w, signs, pl, shown), B, lamps, shown));
  const floors = districts.flatMap(floorsOf);
  const key = floors.map((f) => `${f.x},${f.y},${f.isNew ? 1 : 0}`).join(';');
  if (key !== w.shown.floors && placeFloors(w.floors, floors)) {
    w.shown.floors = key;
    floorsMoved = true;
  }
  return { parts: changed, floors: floorsMoved };
}

/** Whether the floors still fit their instances; a tower that outgrew them needs the world built again. */
export function floorsFit(w: VoxelWorld, districts: DistrictView[]): boolean {
  return districts.reduce((n, d) => n + d.shipped, 0) <= w.floors.day.instanceMatrix.count;
}

function dropPart(p: Part) {
  for (const m of p.meshes) {
    m.removeFromParent();
    m.geometry.dispose();
  }
}

/** Every lamp: the static ones and those of the parts (memory lane's flames). */
export function allLamps(w: VoxelWorld): Lamp[] {
  return [...w.lamps, ...[...w.parts.values()].flatMap((p) => p.lamps)];
}

function lightLamps(lamps: Lamp[], night: boolean, storm: boolean) {
  for (const l of lamps) {
    const on = night || (storm && !l.small);
    setRange(l.bulb, on ? { color: l.small ? '#FFD27A' : '#ffffff', glow: 1 } : { color: l.small ? '#EADFC6' : '#CFC8B8', glow: 0 });
  }
}

/** Lamps, windows and floors for the hour: lit at night (and the big lamps in a storm). */
export function lightWorld(w: VoxelWorld, night: boolean, storm: boolean) {
  w.lit = { night, storm };
  for (const win of w.ownerWins) setRange(win, night ? { tile: 'windowLit', color: '#ffffff', glow: 1 } : { tile: 'window', color: '#ffffff', glow: 0 });
  lightLamps(allLamps(w), night, storm);
  if (w.ownerLamp) setRange(w.ownerLamp, night ? { color: '#ffffff', glow: 1 } : { color: '#CFC8B8', glow: 0 });
  w.pools.visible = night;
  w.floors.day.visible = !night;
  w.floors.night.visible = night;
}

/** Frees everything the world made; the shared block materials stay. */
export function disposeWorld(w: VoxelWorld, shared: Set<THREE.Material>) {
  w.group.removeFromParent();
  w.group.traverse((o) => {
    const m = o as THREE.Mesh;
    if (!m.isMesh) return;
    m.geometry.dispose();
    if (m instanceof THREE.InstancedMesh) m.dispose();
    const mat = m.material as THREE.Material;
    if (!shared.has(mat)) mat.dispose();
  });
}
