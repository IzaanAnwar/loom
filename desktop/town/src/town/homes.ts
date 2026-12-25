// Every session's home: a cottage on its lot, its porch desk and its helpers' stalls, baked together into a few
// draws and rebuilt only when homes move, come or go. What changes often draws as instances: a pane per
// resident (lit by status, the town's view from far away) and the mailbox flags.
import * as THREE from 'three';
import { bake } from '../bake';
import { put, type TownKit } from './kit';
import { seatAt } from './layout';
import type { HomeNode, Pane } from './spec';
import { house } from './world';

const HOUSE_Z = -4.75;
const HOUSE_W = 5.6;
const MAX_PANES = 9;

/** Pane colours by status: warm while busy, cool while idle, dark while resting, orange while it needs the owner,
 *  red while blocked. */
const PANE_DAY: Record<Pane, string> = { busy: '#FFC35A', idle: '#A9CBDC', resting: '#55627A', needs: '#FF8A3D', blocked: '#C8463C', dark: '#2A2F3A' };
const PANE_NIGHT: Record<Pane, string> = { busy: '#FFC35A', idle: '#3A4660', resting: '#1E2533', needs: '#FF8A3D', blocked: '#E0453A', dark: '#11141B' };

const M4 = new THREE.Matrix4();
const C = new THREE.Color();
const ZERO = new THREE.Matrix4().makeScale(0, 0, 0);

export class Homes {
  readonly group = new THREE.Group();
  private baked: THREE.Mesh[] = [];
  private built = '';
  private panes: THREE.InstancedMesh;
  private flags: THREE.InstancedMesh;
  private slots: { x: number; y: number; z: number; w: number; h: number }[][] = [];
  private order: string[] = [];

  constructor(
    private readonly k: TownKit,
    capacity: number,
  ) {
    this.panes = new THREE.InstancedMesh(k.G.box, k.M.pane, Math.max(1, capacity * MAX_PANES));
    this.panes.count = 0;
    this.flags = new THREE.InstancedMesh(k.G.box, k.M.red, Math.max(1, capacity));
    this.flags.count = 0;
    for (const im of [this.panes, this.flags]) {
      im.frustumCulled = false;
      this.group.add(im);
    }
  }

  /** Brings the homes to `homes`; returns whether anything was rebuilt. */
  sync(homes: Map<string, HomeNode>, night: boolean): boolean {
    const list = [...homes.values()].sort((a, b) => a.key.localeCompare(b.key));
    const shape = list.map((h) => `${h.key}@${h.x},${h.z},${h.hue},${h.panes.length}`).join('|');
    const rebuilt = shape !== this.built;
    if (rebuilt) this.rebuild(list, shape);
    this.paint(list, night);
    return rebuilt;
  }

  private rebuild(list: HomeNode[], shape: string) {
    for (const m of this.baked) {
      m.removeFromParent();
      m.geometry.dispose();
    }
    const { G, M } = this.k;
    const stat = new THREE.Group();
    this.slots = [];
    this.order = list.map((h) => h.key);
    for (const h of list) {
      const home = new THREE.Group();
      home.position.set(h.x, 0, h.z);
      stat.add(home);
      const c = house(this.k, home, HOUSE_W, 4.3, 3.0, this.k.roof(h.hue), { winX: [-1.8, 1.8] });
      c.g.position.set(0, 0, HOUSE_Z);
      put(home, G.box, M.plank, 0, 0.12, -1.35, 5.4, 0.24, 2.4);
      for (const x of [-2.4, 2.4]) {
        put(home, G.cyl, M.pot, x, 0.45, -0.7, 0.5, 0.42, 0.5);
        put(home, G.ico, M.leaf, x, 0.95, -0.7, 0.75, 0.7, 0.75);
      }
      desk(this.k, home, 0, -0.42, 1.8, h.hue);
      for (let i = 0; i < h.panes.length - 1; i++) {
        const s = seatAt({ x: 0, z: 0, pinned: false }, i);
        desk(this.k, home, s.x, s.z + 0.68, 1.35, h.hue);
      }
      // the mailbox; its flag is an instance, up while letters wait
      put(home, G.cyl8, M.woodDark, 3.4, 0.55, 0.5, 0.1, 1.1, 0.1);
      put(home, G.box, this.k.tint(h.hue), 3.4, 1.22, 0.5, 0.45, 0.4, 0.7);
      put(home, G.plane, M.blob, 0, 0.02, HOUSE_Z, 8, 1, 7, 0, false, false);
      // panes: the two front windows are the session's; a row under the eaves has one per helper
      const fz = h.z + HOUSE_Z + 4.3 / 2 + 0.06;
      const slots = c.windows.map((w) => ({ x: h.x + w.x, y: w.y, z: fz, w: 0.95, h: 0.85 }));
      const helpers = Math.min(MAX_PANES - 1, h.panes.length - 1);
      for (let i = 0; i < helpers; i++) slots.push({ x: h.x - 2.1 + (i * 4.2) / Math.max(1, MAX_PANES - 2), y: 2.98, z: fz, w: 0.4, h: 0.36 });
      this.slots.push(slots);
    }
    this.baked = bake(stat);
    for (const m of this.baked) this.group.add(m);
    this.built = shape;
  }

  private paint(list: HomeNode[], night: boolean) {
    const colours = night ? PANE_NIGHT : PANE_DAY;
    let n = 0,
      f = 0;
    list.forEach((h, i) => {
      const slots = this.slots[this.order.indexOf(h.key)] ?? this.slots[i];
      if (!slots) return;
      slots.forEach((s, j) => {
        // both front windows show the session; each small pane a helper
        const pane = j < 2 ? h.panes[0] : h.panes[j - 1];
        this.panes.setMatrixAt(n, M4.makeScale(s.w, s.h, 0.05).setPosition(s.x, s.y, s.z));
        this.panes.setColorAt(n++, C.set(colours[pane ?? 'dark']));
      });
      this.flags.setMatrixAt(f++, h.flag ? M4.makeScale(0.04, 0.32, 0.18).setPosition(h.x + 3.66, 1.45, h.z + 0.65) : ZERO);
    });
    this.panes.count = n;
    this.flags.count = f;
    this.panes.instanceMatrix.needsUpdate = this.flags.instanceMatrix.needsUpdate = true;
    if (this.panes.instanceColor) this.panes.instanceColor.needsUpdate = true;
  }

  dispose() {
    for (const m of this.baked) m.geometry.dispose();
    this.panes.dispose();
    this.flags.dispose();
  }
}

/** A desk with its laptop and chair, facing +z. */
function desk(k: TownKit, parent: THREE.Object3D, x: number, z: number, w: number, hue: string) {
  const { G, M } = k;
  const g = new THREE.Group();
  g.position.set(x, 0, z);
  parent.add(g);
  put(g, G.box, M.wood, 0, 0.74, 0, w, 0.07, 0.78);
  put(g, G.box, k.tint('#' + new THREE.Color(hue).lerp(new THREE.Color('#ffffff'), 0.35).getHexString()), 0, 0.4, 0.33, w - 0.1, 0.62, 0.05);
  for (const sx of [-1, 1]) put(g, G.box, M.woodDark, sx * (w / 2 - 0.08), 0.37, 0, 0.07, 0.72, 0.7);
  put(g, G.box, M.metal, 0, 0.79, -0.12, 0.6, 0.025, 0.42);
  const lid = put(g, G.box, M.metal, 0, 0.98, 0.1, 0.6, 0.4, 0.025);
  lid.rotation.x = -0.25;
  put(g, G.cyl8, M.white, w / 2 - 0.25, 0.83, -0.15, 0.13, 0.17, 0.13);
  put(g, G.box, M.fabric, 0, 0.47, -0.78, 0.55, 0.09, 0.52);
  put(g, G.box, M.fabric, 0, 0.8, -1.04, 0.55, 0.6, 0.08);
  put(g, G.cyl8, M.metal, 0, 0.24, -0.78, 0.06, 0.45, 0.06);
  put(g, G.plane, M.blob, 0, 0.02, -0.3, w + 0.8, 1, 2.2, 0, false, false);
}
