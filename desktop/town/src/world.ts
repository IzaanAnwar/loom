// The office itself, built from primitives: floor and walls with windows, the entrance, the coffee corner, the
// owner's glass office with its "need you" board, the meeting table, and a pod or a lounge on every lot.
// Desks, chairs, monitors and rugs repeat in every lot, so each part is one InstancedMesh: about 20 draw calls
// for all furniture, whatever the room's size.
import * as THREE from 'three';
import { HELPER_XS, seatOf, type Floor } from './layout';
import { bake, sway, swayTime } from './bake';
import { addMesh, type Kit } from './materials';

const PENDANT_LIGHTS = 6;
const STEAM_DESKS = 8;
const C_BUSY = new THREE.Color(1.5, 1.6, 1.7);
const C_IDLE = new THREE.Color(0.16, 0.2, 0.26);
const C_OFF = new THREE.Color(0.02, 0.022, 0.026);
const ZERO = new THREE.Matrix4().makeScale(0, 0, 0);
const PUFF = new THREE.Matrix4();
const BULB_NIGHT = new THREE.Color(2.6, 1.8, 1.0);
const BULB_DAY = new THREE.Color(0.85, 0.82, 0.75);

type Part = 'deskTop' | 'deskLeg' | 'chairSeat' | 'chairBack' | 'chairPost' | 'chairBase' | 'monitor' | 'stand' | 'screen' | 'keyboard'
  | 'rug' | 'blob' | 'pot' | 'sprout' | 'mug' | 'lampCord' | 'lampShade' | 'lampBulb' | 'pool';

/** The instances of one desk (or of a lot's shared props, seat -9), so a hidden desk can be zero-scaled. */
interface Slot {
  seat: number;
  ranges: [Part, number, number][];
}

/** What each lot shows: its session's colour, and per seat whether the screen is busy, idle or off. */
export interface LotState {
  hue: string | null;
  helpers: number;
  screens: Map<number, 'busy' | 'idle'>;
}

export interface Theme {
  night: boolean;
  /** Local hour for the sun, 7 to 18.5. */
  hour: number;
}

const mtx = (x: number, y: number, z: number, sx: number, sy: number, sz: number, ry = 0) =>
  new THREE.Matrix4().compose(new THREE.Vector3(x, y, z), new THREE.Quaternion().setFromEuler(new THREE.Euler(0, ry, 0)), new THREE.Vector3(sx, sy, sz));

export class World {
  readonly group = new THREE.Group();
  /** The merged furniture of the room and of each lounge; their geometry is this world's to free. */
  private baked: THREE.Mesh[] = [];
  private loungeBaked: THREE.Mesh[] = [];
  private inst = {} as Record<Part, THREE.InstancedMesh>;
  private base = {} as Record<Part, THREE.Matrix4[]>;
  private slots: Slot[][] = [];
  private screenAt: { seat: number; i: number }[][] = [];
  private rugAt: number[] = [];
  private lounges: THREE.Group | null = null;
  private shown = '';
  private podSet = '';
  private painted = '';
  private steam: { lot: number; ph: number }[] = [];
  private puffs: THREE.InstancedMesh;
  private sun = new THREE.DirectionalLight('#FFE2BD', 2.6);
  private hemi = new THREE.HemisphereLight('#EEF3FF', '#B89F84', 1.0);
  private moon = new THREE.DirectionalLight('#9DB4FF', 0);
  private pendants: THREE.PointLight[] = [];
  private theme: Theme = { night: false, hour: 16.8 };

  constructor(
    private readonly kit: Kit,
    readonly floor: Floor,
  ) {
    this.buildRoom();
    this.buildFurniture();
    this.baked = bake(this.group);
    sway(kit.M.leaf);
    sway(kit.M.leafDark);
    this.puffs = new THREE.InstancedMesh(kit.G.sphere, kit.M.steam, STEAM_DESKS * 3);
    this.puffs.renderOrder = 3;
    this.puffs.count = 0;
    this.puffs.frustumCulled = false;
    this.group.add(this.puffs);
    this.buildLights();
  }

  private plant(parent: THREE.Object3D, x: number, z: number, s = 1, white = false) {
    const { G, M } = this.kit;
    const g = new THREE.Group();
    g.position.set(x, 0, z);
    g.scale.setScalar(s);
    addMesh(g, G.cyl, white ? M.potWhite : M.pot, 0, 0.22, 0, 0.42, 0.44, 0.42);
    const leaves = [[0, 0.75, 0, 0.62], [0.16, 0.98, 0.06, 0.48], [-0.14, 1.05, -0.08, 0.44], [0.02, 1.25, 0.02, 0.36], [-0.05, 0.62, 0.18, 0.4]];
    leaves.forEach(([lx, ly, lz, ls], i) => addMesh(g, G.leaf, i % 2 ? M.leafDark : M.leaf, lx, ly, lz, ls, ls * 1.1, ls, i));
    addMesh(g, G.plane, M.blob, 0, 0.004, 0, 0.9, 1, 0.9, 0, false, false);
    parent.add(g);
    return g;
  }

  private desk(parent: THREE.Object3D, x: number, z: number, w: number, d: number) {
    const { G, M } = this.kit;
    addMesh(parent, G.box, M.wood, x, 0.74, z, w, 0.05, d);
    addMesh(parent, G.box, M.white, x - w / 2 + 0.05, 0.36, z, 0.05, 0.72, d * 0.9);
    addMesh(parent, G.box, M.white, x + w / 2 - 0.05, 0.36, z, 0.05, 0.72, d * 0.9);
    addMesh(parent, G.plane, M.blob, x, 0.004, z, w * 1.15, 1, d * 1.6, 0, false, false);
  }

  private chair(parent: THREE.Object3D, x: number, z: number, rot: number) {
    const { G, M } = this.kit;
    const g = new THREE.Group();
    g.position.set(x, 0, z);
    g.rotation.y = rot;
    addMesh(g, G.box, M.fabric, 0, 0.46, 0, 0.46, 0.08, 0.46);
    addMesh(g, G.box, M.fabric, 0, 0.78, -0.22, 0.46, 0.52, 0.07);
    addMesh(g, G.cyl, M.metal, 0, 0.23, 0, 0.06, 0.42, 0.06);
    addMesh(g, G.cyl, M.dark, 0, 0.03, 0, 0.5, 0.04, 0.5);
    parent.add(g);
  }

  private buildRoom() {
    const { G, M, T } = this.kit;
    const f = this.floor,
      w = this.group;
    const { x0, x1, z0, z1, cx, cz } = f.bounds;
    addMesh(w, G.plane, M.floor, cx, 0, cz, x1 - x0, 1, z1 - z0, 0, false, true);
    T.floor.repeat.set((x1 - x0) / 5, (z1 - z0) / 5);
    addMesh(w, G.box, M.wallTrim, cx, -0.17, cz, x1 - x0 + 0.3, 0.3, z1 - z0 + 0.3, 0, false, true);
    // the back wall with windows: a cutaway diorama has only the back and left walls
    const H = 3.3,
      Tk = 0.22,
      winW = 2.3,
      gap = 1.6,
      sill = 0.85,
      top = 2.65;
    const nw = Math.max(1, Math.floor((x1 - x0 - 10) / (winW + gap)));
    let cursor = x0;
    for (let i = 0; i < nw; i++) {
      const wx = x0 + 2.4 + i * (winW + gap);
      addMesh(w, G.box, M.wall, (cursor + wx) / 2, H / 2, z0, wx - cursor, H, Tk);
      addMesh(w, G.box, M.wall, wx + winW / 2, sill / 2, z0, winW, sill, Tk);
      addMesh(w, G.box, M.wall, wx + winW / 2, (top + H) / 2, z0, winW, H - top, Tk);
      addMesh(w, G.box, M.white, wx + winW / 2, sill, z0 + 0.12, winW + 0.1, 0.06, 0.26);
      addMesh(w, G.vplane, M.sky, wx + winW / 2, (sill + top) / 2, z0 - 0.08, winW, top - sill, 1, 0, false, false);
      for (const [fx, fy, fw, fh] of [[wx, (sill + top) / 2, 0.06, top - sill], [wx + winW, (sill + top) / 2, 0.06, top - sill], [wx + winW / 2, (sill + top) / 2, 0.05, top - sill], [wx + winW / 2, top, winW, 0.06]])
        addMesh(w, G.box, M.white, fx, fy, z0, fw, fh, Tk + 0.04, 0, true, false);
      cursor = wx + winW;
    }
    addMesh(w, G.box, M.wall, (cursor + x1) / 2, H / 2, z0, x1 - cursor, H, Tk);
    addMesh(w, G.box, M.wallTrim, cx, 0.06, z0 + 0.13, x1 - x0, 0.12, 0.04, 0, false, true);
    // the left wall with the entrance
    const dz = f.entrance.z;
    addMesh(w, G.box, M.wall, x0, H / 2, (z0 + dz - 0.7) / 2, Tk, H, dz - 0.7 - z0);
    addMesh(w, G.box, M.wall, x0, H / 2, (dz + 0.7 + z1) / 2, Tk, H, z1 - dz - 0.7);
    addMesh(w, G.box, M.wall, x0, (2.4 + H) / 2, dz, Tk, H - 2.4, 1.4);
    addMesh(w, G.box, M.dark, x0 + 0.02, 1.2, dz, 0.06, 2.4, 1.36, 0, false, true);
    addMesh(w, G.box, M.wood, x0 + 0.06, 1.2, dz - 0.05, 0.05, 2.3, 1.2);
    addMesh(w, G.box, M.metal, x0 + 0.14, 1.05, dz + 0.45, 0.06, 0.06, 0.22);
    addMesh(w, G.box, M.wallTrim, x0 + 0.13, 0.06, cz, 0.04, 0.12, z1 - z0);
    addMesh(w, G.vplane, M.sign, x1 - 4.2, 2.3, z0 + 0.12, 1.6, 0.4, 1, 0, false, false);
    for (let k = 0; k < 3; k++) {
      const az = z0 + 2.2 + k * 1.3;
      addMesh(w, G.box, M.frame, x0 + 0.14, 1.85, az, 0.04, 0.95, 0.78, 0, false, false);
      addMesh(w, G.vplane, M.art[k], x0 + 0.17, 1.85, az, 0.66, 0.84, 1, Math.PI / 2, false, false);
    }
    this.buildCoffee();
    this.buildOwnerOffice();
    // the meeting table, front right
    const mt = f.meeting;
    addMesh(w, G.cyl, M.wood, mt.x, 0.74, mt.z, 2.2, 0.06, 2.2);
    addMesh(w, G.cyl, M.white, mt.x, 0.37, mt.z, 0.18, 0.72, 0.18);
    addMesh(w, G.plane, M.blob, mt.x, 0.004, mt.z, 3.4, 1, 3.4, 0, false, false);
    for (let k = 0; k < 5; k++) {
      const a = (k / 5) * Math.PI * 2 + 0.3;
      this.chair(w, mt.x + Math.cos(a) * 1.45, mt.z + Math.sin(a) * 1.45, Math.atan2(-Math.cos(a), -Math.sin(a)) + Math.PI);
    }
    this.plant(w, x0 + 0.8, z0 + 0.9, 1.25);
    this.plant(w, x0 + 0.8, z1 - 0.8, 1.0);
    this.plant(w, x1 - 0.8, z1 - 0.8, 1.15);
    this.plant(w, f.office.x0 - 0.8, z0 + 0.8, 1.1);
    for (let i = 0; i < f.lanes.length - 2; i++) this.plant(w, f.lanes[i + 1], z0 + 0.9, 0.85, i % 2 === 1);
  }

  private buildCoffee() {
    const { G, M } = this.kit;
    const w = this.group,
      { x0 } = this.floor.bounds,
      cz = this.floor.coffeeTable.z,
      ccx = x0 + 0.55;
    addMesh(w, G.box, M.wood, ccx, 0.92, cz, 0.85, 0.06, 3.2);
    addMesh(w, G.box, M.white, ccx, 0.45, cz, 0.8, 0.88, 3.1);
    addMesh(w, G.box, M.machine, ccx, 1.22, cz - 0.9, 0.5, 0.55, 0.45);
    addMesh(w, G.box, M.dark, ccx + 0.2, 1.14, cz - 0.9, 0.12, 0.2, 0.3);
    addMesh(w, G.sphere, M.led, ccx + 0.27, 1.4, cz - 0.78, 0.04, 0.04, 0.04, 0, false, false);
    for (let i = 0; i < 4; i++) addMesh(w, G.cyl, M.mug, ccx + 0.05, 1.0, cz + 0.2 + i * 0.22, 0.12, 0.13, 0.12);
    addMesh(w, G.box, M.white, x0 + 0.3, 1.6, cz + 0.6, 0.35, 0.03, 1.6);
    this.plant(w, ccx + 0.05, cz + 1.35, 0.55, true);
    const t = this.floor.coffeeTable;
    addMesh(w, G.cyl, M.wood, t.x, 1.05, t.z, 1.1, 0.05, 1.1);
    addMesh(w, G.cyl, M.metal, t.x, 0.52, t.z, 0.08, 1.04, 0.08);
    addMesh(w, G.cyl, M.metal, t.x, 0.02, t.z, 0.6, 0.04, 0.6);
    addMesh(w, G.plane, M.blob, t.x, 0.004, t.z, 1.8, 1, 1.8, 0, false, false);
  }

  private buildOwnerOffice() {
    const { G, M } = this.kit;
    const { x1, z0 } = this.floor.bounds,
      { x0: ox0, z1: oz1 } = this.floor.office;
    const o = new THREE.Group();
    this.group.add(o);
    addMesh(o, G.plane, M.officeFloor, (ox0 + x1) / 2, 0.006, (z0 + oz1) / 2, x1 - ox0 - 0.2, 1, oz1 - z0 - 0.2, 0, false, true);
    addMesh(o, G.vplane, M.glass, ox0, 1.5, (z0 + oz1) / 2, oz1 - z0, 3.0, 1, Math.PI / 2, false, false);
    addMesh(o, G.vplane, M.glass, (ox0 + 1.6 + x1) / 2, 1.5, oz1, x1 - ox0 - 1.6, 3.0, 1, 0, false, false);
    for (const [px, pz] of [[ox0, z0 + 0.1], [ox0, oz1], [ox0 + 1.6, oz1], [x1 - 0.1, oz1]]) addMesh(o, G.box, M.frame, px, 1.5, pz, 0.07, 3.0, 0.07);
    addMesh(o, G.box, M.frame, ox0, 3.0, (z0 + oz1) / 2, 0.07, 0.07, oz1 - z0);
    addMesh(o, G.box, M.frame, (ox0 + x1) / 2, 3.0, oz1, x1 - ox0, 0.07, 0.07);
    const d = this.floor.ownerDesk;
    this.desk(o, d.x, d.z, 2.1, 0.9);
    addMesh(o, G.box, M.dark, d.x + 0.3, 1.08, d.z - 0.3, 0.7, 0.42, 0.04);
    addMesh(o, G.vplane, M.ownerScreen, d.x + 0.3, 1.08, d.z - 0.32, 0.64, 0.36, 1, Math.PI, false, false);
    this.chair(o, d.x, d.z - 0.85, 0);
    for (let s = 0; s < 4; s++) {
      addMesh(o, G.box, M.wood, x1 - 0.35, 0.5 + s * 0.55, z0 + 3.6, 0.5, 0.04, 1.6);
      for (let b = 0; b < 6; b++) addMesh(o, G.box, M.book[(s + b) % 6], x1 - 0.38, 0.68 + s * 0.55, z0 + 2.95 + b * 0.22, 0.36, 0.32 + (b % 3) * 0.04, 0.12);
    }
    this.plant(o, ox0 + 0.7, z0 + 0.8, 0.9);
    // the board glows on the office's back wall, facing the room
    // to the right of the owner's desk, so the owner's name tag never covers it from the room camera
    const bx = this.floor.boardRight - 1.15;
    addMesh(o, G.box, M.frame, bx, 2.35, z0 + 0.15, 2.42, 1.12, 0.06, 0, false, false);
    addMesh(o, G.vplane, M.board, bx, 2.35, z0 + 0.19, 2.3, 1.0, 1, 0, false, false);
    // a mat at the glass door, where whoever needs the owner waits
    addMesh(o, G.plane, M.queueMat, ox0 + 0.8, 0.008, oz1 + 0.35, 1.5, 1, 0.5, 0, false, true);
  }

  private buildFurniture() {
    const { G, M } = this.kit;
    const parts: Record<Part, [THREE.BufferGeometry, THREE.Material]> = {
      deskTop: [G.box, M.wood], deskLeg: [G.box, M.white], chairSeat: [G.box, M.fabric], chairBack: [G.box, M.fabric],
      chairPost: [G.cyl, M.metal], chairBase: [G.cyl, M.dark], monitor: [G.box, M.dark], stand: [G.box, M.dark],
      screen: [G.vplane, M.screen], keyboard: [G.box, M.keyboard], rug: [G.plane, M.rug], blob: [G.plane, M.blob],
      pot: [G.cyl, M.potWhite], sprout: [G.leaf, M.leaf], mug: [G.cyl, M.mug],
      lampCord: [G.cyl, M.dark], lampShade: [G.cone, M.shade], lampBulb: [G.sphere, M.bulb], pool: [G.plane, M.pool],
    };
    const list = Object.fromEntries(Object.keys(parts).map((k) => [k, [] as THREE.Matrix4[]])) as Record<Part, THREE.Matrix4[]>;
    const keys = Object.keys(parts) as Part[];
    const counts = () => Object.fromEntries(keys.map((k) => [k, list[k].length])) as Record<Part, number>;
    const ranges = (from: Record<Part, number>): [Part, number, number][] =>
      keys.filter((k) => list[k].length > from[k]).map((k) => [k, from[k], list[k].length]);
    const f = this.floor;
    f.lots.forEach((l, li) => {
      this.rugAt[li] = list.rug.length;
      list.rug.push(mtx(l.x, 0.003, l.z - 0.35, 5.3, 1, 5.3));
      const desks = [{ x: l.x, z: l.z - 1.55, w: 1.95, d: 0.88, seat: -1 }];
      for (let i = 0; i < 6; i++) desks.push({ x: l.x + HELPER_XS[i % 3], z: i < 3 ? l.z - 0.2 : l.z + 0.6, w: 1.18, d: 0.66, seat: i });
      this.screenAt[li] = [];
      this.slots[li] = [{ seat: -9, ranges: [['rug', this.rugAt[li], this.rugAt[li] + 1]] }];
      for (const d of desks) {
        const start = counts();
        list.deskTop.push(mtx(d.x, 0.74, d.z, d.w, 0.05, d.d));
        list.deskLeg.push(mtx(d.x - d.w / 2 + 0.05, 0.36, d.z, 0.05, 0.72, d.d * 0.9), mtx(d.x + d.w / 2 - 0.05, 0.36, d.z, 0.05, 0.72, d.d * 0.9));
        list.blob.push(mtx(d.x, 0.004, d.z, d.w * 1.1, 1, d.d * 1.5));
        const s = seatOf(f, li, d.seat),
          toChair = s.z < d.z ? -1 : 1;
        const mz = d.z - toChair * (d.d / 2 - 0.12),
          facing = toChair < 0 ? Math.PI : 0,
          off = d.seat < 0 ? 0.35 : 0;
        list.monitor.push(mtx(d.x + off, 1.08, mz, d.seat < 0 ? 0.78 : 0.6, 0.42, 0.04, facing));
        list.stand.push(mtx(d.x + off, 0.86, mz - toChair * 0.03, 0.05, 0.22, 0.05, facing));
        this.screenAt[li].push({ seat: d.seat, i: list.screen.length });
        list.screen.push(mtx(d.x + off, 1.08, mz + toChair * 0.023, d.seat < 0 ? 0.72 : 0.54, 0.36, 1, facing));
        list.keyboard.push(mtx(d.x + off * 0.4, 0.775, d.z + toChair * (d.d / 2 - 0.2), 0.44, 0.02, 0.14));
        list.chairSeat.push(mtx(s.x, 0.46, s.z, 0.48, 0.08, 0.48, s.rot));
        const back = new THREE.Vector3(0, 0, -0.23).applyAxisAngle(new THREE.Vector3(0, 1, 0), s.rot);
        list.chairBack.push(mtx(s.x + back.x, 0.79, s.z + back.z, 0.48, 0.54, 0.07, s.rot));
        list.chairPost.push(mtx(s.x, 0.23, s.z, 0.06, 0.42, 0.06));
        list.chairBase.push(mtx(s.x, 0.03, s.z, 0.52, 0.04, 0.52));
        this.slots[li].push({ seat: d.seat, ranges: ranges(start) });
      }
      const props = counts();
      list.pot.push(mtx(l.x - 0.75, 0.84, l.z - 1.75, 0.16, 0.18, 0.16));
      list.sprout.push(mtx(l.x - 0.75, 1.02, l.z - 1.75, 0.24, 0.26, 0.24, li));
      list.mug.push(mtx(l.x - 0.45, 0.82, l.z - 1.35, 0.09, 0.11, 0.09));
      // two pendant lamps beside the desks, with a pool of light under each at night
      for (const sx of [-2.25, 2.25]) {
        const lx = l.x + sx,
          lz = l.z - 0.5;
        list.lampCord.push(mtx(lx, 3.7, lz, 0.02, 1.2, 0.02));
        list.lampShade.push(mtx(lx, 3.0, lz, 0.62, 0.34, 0.62));
        list.lampBulb.push(mtx(lx, 2.86, lz, 0.17, 0.12, 0.17));
        list.pool.push(mtx(lx, 0.012, lz, 3.6, 1, 3.6));
      }
      this.slots[li].push({ seat: -9, ranges: ranges(props) });
    });
    const noCast = new Set<Part>(['rug', 'blob', 'screen', 'lampBulb', 'pool', 'lampCord', 'lampShade']);
    const noReceive = new Set<Part>(['screen', 'lampBulb', 'blob', 'pool']);
    for (const k of keys) {
      const im = new THREE.InstancedMesh(parts[k][0], parts[k][1], list[k].length);
      list[k].forEach((m, i) => im.setMatrixAt(i, m));
      im.castShadow = !noCast.has(k);
      im.receiveShadow = !noReceive.has(k);
      im.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
      if (k === 'screen' || k === 'rug') for (let i = 0; i < list[k].length; i++) im.setColorAt(i, C_OFF);
      im.renderOrder = k === 'rug' ? -2 : k === 'blob' ? -1 : k === 'pool' ? 1 : 0;
      this.group.add(im);
      this.inst[k] = im;
    }
    this.base = list;
  }

  /** Which lots are pods and how many helper desks each shows: one per helper and one spare, at most 6. Other
   *  lots become lounges: a sofa, a coffee table, a bookshelf and a floor lamp. */
  setPods(pods: Set<number>, helpers: (lot: number) => number) {
    const need = this.floor.lots.map((_, li) => (pods.has(li) ? Math.min(6, helpers(li) + 1) : -99));
    const sig = need.join(',');
    if (sig === this.shown) return;
    const lounges = this.floor.lots.map((_, li) => pods.has(li)).join(',') !== this.podSet;
    this.shown = sig;
    this.podSet = this.floor.lots.map((_, li) => pods.has(li)).join(',');
    this.floor.lots.forEach((_, li) => {
      for (const s of this.slots[li]) {
        const show = s.seat < need[li];
        for (const [k, a, b] of s.ranges) for (let i = a; i < b; i++) this.inst[k].setMatrixAt(i, show ? this.base[k][i] : ZERO);
      }
    });
    for (const k of Object.keys(this.inst) as Part[]) this.inst[k].instanceMatrix.needsUpdate = true;
    if (lounges) this.buildLounges(pods);
    this.painted = '';
  }

  private buildLounges(pods: Set<number>) {
    const { G, M } = this.kit;
    if (this.lounges) this.group.remove(this.lounges);
    for (const m of this.loungeBaked) m.geometry.dispose();
    // every lounge bakes into one set of meshes, a draw per material for all of them
    const all = new THREE.Group();
    this.group.add(all);
    this.lounges = all;
    this.floor.lots.forEach((l, li) => {
      if (pods.has(li)) return;
      const g = new THREE.Group();
      g.position.set(l.x, 0, l.z - 0.4);
      all.add(g);
      addMesh(g, G.cyl, M.roundRug, 0, 0.006, 0.3, 4.6, 0.01, 3.6, 0, false, true);
      addMesh(g, G.box, M.sofa, 0, 0.3, -0.9, 2.6, 0.42, 0.95);
      addMesh(g, G.box, M.sofa, 0, 0.72, -1.3, 2.6, 0.62, 0.22);
      for (const x of [-1.38, 1.38]) addMesh(g, G.box, M.sofa, x, 0.5, -0.9, 0.22, 0.62, 0.95);
      for (const x of [-0.65, 0.65]) addMesh(g, G.box, M.cushion, x, 0.58, -1.12, 0.62, 0.42, 0.14).rotation.x = -0.2;
      addMesh(g, G.cyl, M.wood, 0, 0.42, 0.45, 1.3, 0.05, 0.8);
      addMesh(g, G.cyl, M.white, 0, 0.2, 0.45, 0.12, 0.4, 0.12);
      addMesh(g, G.plane, M.blob, 0, 0.004, 0.45, 1.6, 1, 1.2, 0, false, false);
      addMesh(g, G.cyl, M.mug, 0.3, 0.5, 0.4, 0.1, 0.12, 0.1);
      for (let b = 0; b < 3; b++) addMesh(g, G.box, M.book[b + 2], -0.35 + b * 0.04, 0.47 + b * 0.04, 0.5, 0.36, 0.04, 0.26, 0.3 * b);
      addMesh(g, G.box, M.shelf, 2.3, 0.95, -0.9, 0.42, 1.9, 1.3);
      for (let r = 0; r < 4; r++)
        for (let b = 0; b < 5; b++) addMesh(g, G.box, M.book[(r + b + li) % 6], 2.1, 0.36 + r * 0.44, -1.4 + b * 0.24, 0.1, 0.3 + ((b + r) % 3) * 0.04, 0.16, 0, false, false);
      addMesh(g, G.cyl, M.metal, -2.2, 0.8, -1.1, 0.04, 1.6, 0.04);
      addMesh(g, G.cyl, M.dark, -2.2, 0.02, -1.1, 0.4, 0.04, 0.4);
      addMesh(g, G.cone, M.shade, -2.2, 1.65, -1.1, 0.5, 0.36, 0.5);
      addMesh(g, G.sphere, M.bulb, -2.2, 1.55, -1.1, 0.14, 0.1, 0.14, 0, false, false);
      this.plant(g, 2.2, 0.9, 0.95);
      this.plant(g, -1.9, 1.1, 0.75, true);
    });
    this.loungeBaked = bake(all);
  }

  private buildLights() {
    this.sun.castShadow = true;
    this.sun.shadow.mapSize.set(2048, 2048);
    const b = this.floor.bounds;
    const ext = Math.max(b.x1 - b.x0, b.z1 - b.z0) * 0.72;
    Object.assign(this.sun.shadow.camera, { left: -ext, right: ext, top: ext, bottom: -ext, near: 1, far: 160 });
    this.sun.shadow.bias = -0.0004;
    this.sun.shadow.normalBias = 0.035;
    this.sun.shadow.radius = 3;
    this.group.add(this.hemi, this.sun, this.sun.target, this.moon);
    for (let i = 0; i < PENDANT_LIGHTS; i++) {
      const p = new THREE.PointLight('#FFC98A', 0, 11, 2);
      this.group.add(p);
      this.pendants.push(p);
    }
  }

  /** Day follows the hour in the light look; the dark look is the office at night, with the pendants on. */
  setTheme(theme: Theme, scene: THREE.Scene, renderer: THREE.WebGLRenderer) {
    this.theme = theme;
    const { M } = this.kit;
    const b = this.floor.bounds,
      c = new THREE.Vector3(b.cx, 0, b.cz);
    if (!theme.night) {
      const h = Math.min(18.5, Math.max(7, theme.hour)),
        noon = 1 - Math.abs(h - 12.5) / 6;
      const elev = 0.3 + 0.75 * noon,
        az = ((h - 12.5) / 6) * 0.9;
      const dir = new THREE.Vector3(-Math.sin(az) * 0.8 - 0.35, Math.tan(elev), -1).normalize();
      this.sun.position.copy(c).addScaledVector(dir, 60);
      this.sun.color.set(noon > 0.6 ? '#FFF1DA' : '#FFD3A0');
      this.sun.intensity = 3.1 + noon * 0.6;
      this.hemi.color.set('#DCE6FF');
      this.hemi.groundColor.set('#9C7B5C');
      this.hemi.intensity = 0.55;
      this.moon.intensity = 0;
      scene.environmentIntensity = 0.22;
      scene.background = new THREE.Color('#DCD3C6');
      M.sky.color.set(noon > 0.6 ? '#CFE6FF' : '#FFD9AE');
      renderer.toneMappingExposure = 0.92;
      M.wall.color.set('#EBE1D2');
      M.floor.color.set('#FFFFFF');
    } else {
      const dir = new THREE.Vector3(-0.5, 0.9, -1).normalize();
      this.sun.position.copy(c).addScaledVector(dir, 60);
      this.sun.color.set('#8FA6E6');
      this.sun.intensity = 0.4;
      this.hemi.color.set('#3B4A75');
      this.hemi.groundColor.set('#2A2018');
      this.hemi.intensity = 0.32;
      this.moon.position.set(b.cx + 30, 25, b.cz + 40);
      this.moon.intensity = 0.25;
      scene.environmentIntensity = 0.12;
      scene.background = new THREE.Color('#0C0E14');
      M.sky.color.set('#1B2A4C');
      renderer.toneMappingExposure = 1.0;
      // the floor and walls drop to lamplight; the pendants' pools carry the warmth
      M.wall.color.set('#8E877D');
      M.floor.color.set('#6A6058');
    }
    this.sun.target.position.copy(c);
    this.painted = '';
  }

  /** Screens glow for a busy occupant, dim for an idle one and stay off at an empty desk; rugs take their
   *  session's colour; pendants light the occupied pods at night. Writes only when something changed. */
  paint(lots: (lot: number) => LotState | null) {
    const night = this.theme.night;
    const states = this.floor.lots.map((_, li) => lots(li));
    let sig = night ? 'n' : 'd';
    for (const s of states) sig += s ? `${s.hue}:${[...s.screens].join(';')}|` : '-|';
    if (sig === this.painted) return;
    this.painted = sig;
    const { M } = this.kit;
    this.floor.lots.forEach((_, li) => {
      const s = states[li];
      for (const { seat, i } of this.screenAt[li]) {
        const st = s?.screens.get(seat);
        this.inst.screen.setColorAt(i, st === 'busy' ? C_BUSY : st === 'idle' ? C_IDLE : C_OFF);
      }
      const rug = s?.hue
        ? new THREE.Color(s.hue).lerp(new THREE.Color(night ? '#3a342c' : '#EFE6DA'), night ? 0.62 : 0.5)
        : new THREE.Color(night ? '#5a5248' : '#D9CFC0');
      this.inst.rug.setColorAt(this.rugAt[li], rug);
    });
    this.inst.screen.instanceColor!.needsUpdate = true;
    this.inst.rug.instanceColor!.needsUpdate = true;
    M.bulb.color.copy(night ? BULB_NIGHT : BULB_DAY);
    this.inst.pool.visible = this.inst.lampCord.visible = this.inst.lampShade.visible = this.inst.lampBulb.visible = night;
    for (const p of this.pendants) p.intensity = 0;
    if (night) {
      let k = 0;
      states.forEach((s, li) => {
        if (!s?.hue || k >= this.pendants.length) return;
        const l = this.floor.lots[li];
        this.pendants[k].position.set(l.x, 3.0, l.z - 0.2);
        this.pendants[k++].intensity = 7;
      });
    }
  }

  /** Steam over the mugs of up to 8 occupied desks. */
  /** Steam over the mugs of up to 8 occupied desks, three puffs each, as one instanced draw. */
  setSteam(lots: number[]) {
    this.steam = lots.slice(0, STEAM_DESKS).map((lot, i) => ({ lot, ph: i * 0.7 }));
    this.puffs.count = this.steam.length * 3;
  }

  /** Ambient life: scrolling code, plants that sway, rising steam. Still under reduced motion. */
  life(dt: number, t: number, reduced: boolean) {
    const { T, M } = this.kit;
    if (!reduced) T.code.offset.y = (T.code.offset.y + dt * 0.06) % 1;
    swayTime.value = reduced ? 0 : t;
    M.steam.opacity = this.theme.night ? 0.3 : 0.5;
    let n = 0;
    for (const s of this.steam) {
      const l = this.floor.lots[s.lot];
      for (let k = 0; k < 3; k++) {
        const u = reduced ? 0.35 + k * 0.2 : (t * 0.45 + s.ph + k / 3) % 1;
        const r = (0.1 + u * 0.17) * (reduced ? 1 : Math.sin(u * Math.PI) * 0.8 + 0.2);
        this.puffs.setMatrixAt(n++, PUFF.makeScale(r, r, r).setPosition(l.x - 0.45 + Math.sin(u * 6 + k) * 0.05, 0.9 + u * 0.55, l.z - 1.35));
      }
    }
    this.puffs.instanceMatrix.needsUpdate = true;
  }

  dispose() {
    for (const im of Object.values(this.inst)) im.dispose();
    this.puffs.dispose();
    for (const m of [...this.baked, ...this.loungeBaked]) m.geometry.dispose();
    this.sun.shadow.map?.dispose();
  }
}
