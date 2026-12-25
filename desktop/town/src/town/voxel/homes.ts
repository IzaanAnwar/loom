// The block homes: a cottage per session on its lot, in its district's materials with a roof in the session's
// colour, a porch desk, a stall per helper with its item on a card, a mailbox whose flag is up while letters
// wait, and chimney smoke while the session is busy. A home is one mesh, rebuilt only when its shape changes;
// windows and desk lamps switch in place.
import * as THREE from 'three';
import { COFFEE, seatAt } from '../layout';
import type { HomeNode, Pane } from '../spec';
import { PAL } from './atlas';
import { Blocks, setRange, type Mark, type Tiles, type VoxelMaterials } from './blocks';
import type { SignSheet } from './signs';
import { mix, PAD_Y } from './world';

interface Kit {
  wall: [Tiles, string];
  post: [Tiles, string];
  base: [Tiles, string];
}

// each district builds in its own materials, so a street says which repo it is before any label does
const KITS: Kit[] = [
  { wall: ['plaster', '#ffffff'], post: [{ side: 'bark', top: 'logTop' }, '#ffffff'], base: ['brick', '#C9BFAE'] },
  { wall: ['brick', '#F0C9B4'], post: [{ side: 'brick', top: 'brick' }, '#C98A72'], base: ['stone', '#ffffff'] },
  { wall: ['stone', '#E4DEEE'], post: [{ side: 'darkwood', top: 'logTop' }, '#ffffff'], base: ['stone', '#B9B2C6'] },
  { wall: ['plank', '#F2E6CF'], post: [{ side: 'plank', top: 'plank' }, '#9C7B5A'], base: ['brick', '#C9BFAE'] },
  { wall: ['plaster', '#F6DFAE'], post: [{ side: 'brick', top: 'brick' }, '#D9B77A'], base: ['sand', '#D8C08C'] },
];
const hash = (s: string) => [...s].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7);
/** A district's houses share one kit, picked by its id, so a street reads as one neighbourhood. */
export const kitOf = (district: string) => KITS[hash(district) % KITS.length];

const ROOFS = ['#E15D6A', '#4A80DD', '#2FA7A0', '#F2C14E', '#8C67D6', '#F29A6B'];
const SMOKE = ['#F4F4F2', '#E6E6E4', '#D8D8D6'];
const ZERO = new THREE.Matrix4().makeScale(0, 0, 0);
const M4 = new THREE.Matrix4(),
  Q = new THREE.Quaternion(),
  V = new THREE.Vector3(),
  S = new THREE.Vector3();

interface Home {
  id: string;
  group: THREE.Group;
  shape: string;
  wins: Mark[];
  desk: Mark;
  stalls: Mark[];
  cards: string[];
  smokeAt: THREE.Vector3;
  smoke: number;
  busy: boolean;
}

/** A desk with a laptop and a chair behind; a helper's desk carries its item on a card. */
function desk(B: Blocks, signs: SignSheet, x: number, z: number, w: number, hue: string, item?: string): { glow: Mark; card?: string } {
  const top = 0.75,
    hw = w / 2;
  B.box(x - hw, top - 0.0625, z - 0.375, x + hw, top, z + 0.375, 'plank');
  B.box(x - hw + 0.0625, 0.125, z + 0.3, x + hw - 0.0625, top - 0.0625, z + 0.36, 'plank', mix(hue, '#ffffff', 0.45));
  for (const sx of [-1, 1]) B.box(x + sx * (hw - 0.0625) - 0.0625, 0, z - 0.3125, x + sx * (hw - 0.0625) + 0.0625, top - 0.0625, z + 0.3125, 'darkwood');
  B.box(x - 0.3, top, z - 0.3, x + 0.3, top + 0.03, z + 0.08, 'iron');
  B.box(x - 0.3, top + 0.03, z + 0.05, x + 0.3, top + 0.42, z + 0.1, { pz: 'iron', nz: 'screen', side: 'iron', top: 'iron' }, '#ffffff', { fit: true });
  // the lid's back mark glows while the worker is busy
  const glow = B.mark(() => B.box(x - 0.0625, top + 0.17, z + 0.1, x + 0.0625, top + 0.295, z + 0.12, 'glow', '#B9BDC4', { faces: ['pz'] }));
  B.box(x + hw - 0.35, top, z - 0.25, x + hw - 0.2, top + 0.17, z - 0.1, 'white', '#F7F3EA');
  B.box(x - 0.28, 0.4, z - 1.04, x + 0.28, 0.5, z - 0.52, 'cloth', '#4A5163');
  B.box(x - 0.28, 0.5, z - 1.1, x + 0.28, 1.1, z - 1.0, 'cloth', '#4A5163');
  B.box(x - 0.04, 0, z - 0.82, x + 0.04, 0.4, z - 0.74, 'iron');
  const s = item ? signs.card(item) : null;
  if (s) B.box(x - 0.45, 0.24, z + 0.36, x + 0.45, 0.58, z + 0.37, 'sign', '#ffffff', { faces: ['pz'], rect: s.rect });
  return { glow, card: s ? item : undefined };
}

/** The coffee corner beside the house: a counter with a machine and two cups, where idle helpers stand. */
function coffeeCorner(B: Blocks) {
  const { x, z } = COFFEE;
  B.box(x - 0.4, 0, z - 0.4, x + 0.4, 0.95, z + 0.4, 'plank', '#9A6A48');
  B.box(x - 0.48, 0.95, z - 0.48, x + 0.48, 1.03, z + 0.48, 'darkwood');
  B.box(x - 0.22, 1.03, z - 0.3, x + 0.18, 1.5, z + 0.05, 'iron');
  B.box(x - 0.12, 1.22, z + 0.05, x + 0.08, 1.3, z + 0.14, 'glow', '#F2B84B', { faces: ['pz'] });
  B.box(x + 0.22, 1.03, z + 0.1, x + 0.34, 1.16, z + 0.22, 'white', '#F7F3EA');
  B.box(x - 0.34, 1.03, z + 0.18, x - 0.22, 1.16, z + 0.3, 'white', '#E86A5C');
}

export class VoxelHomes {
  readonly group = new THREE.Group();
  private homes = new Map<string, Home>();
  private smoke: THREE.InstancedMesh;
  private smokeFree: number[];
  private t = 0;

  constructor(
    private readonly M: VoxelMaterials,
    private readonly signs: SignSheet,
    capacity: number,
  ) {
    const sb = new Blocks();
    sb.box(-0.5, -0.5, -0.5, 0.5, 0.5, 0.5, 'cloth', '#ffffff', { fit: true, ao: 1 });
    this.smoke = new THREE.InstancedMesh(sb.geometry(), M.solidInstanced, capacity * 3);
    this.smoke.frustumCulled = false;
    this.smoke.raycast = () => {};
    this.smoke.castShadow = false;
    for (let i = 0; i < capacity * 3; i++) {
      this.smoke.setMatrixAt(i, ZERO);
      this.smoke.setColorAt(i, new THREE.Color(SMOKE[i % 3]));
    }
    this.smoke.count = capacity * 3;
    this.smokeFree = Array.from({ length: capacity }, (_, i) => capacity - 1 - i);
    this.group.add(this.smoke);
  }

  /** Brings the homes to `homes`; true when a home's shape was rebuilt (the shadows are drawn again). */
  sync(homes: Map<string, HomeNode>, night: boolean): boolean {
    let rebuilt = false;
    for (const [key, h] of this.homes)
      if (!homes.has(key)) {
        this.drop(h);
        this.homes.delete(key);
        rebuilt = true;
      }
    for (const n of homes.values()) {
      const shape = `${n.x},${n.z},${n.hue},${n.district},${n.seed},${n.panes.length},${n.items.join('|')},${n.flag}`;
      let h = this.homes.get(n.key);
      if (h && h.shape !== shape) {
        this.drop(h);
        h = undefined;
      }
      if (!h) {
        const built = this.build(n, shape);
        if (!built) continue;
        this.homes.set(n.key, (h = built));
        rebuilt = true;
      }
      this.paint(h, n.panes, night);
    }
    // smoke stands where it last was until the next ambient step
    this.step(this.t);
    return rebuilt;
  }

  /** Windows lit warm while busy, plain while idle, slate while the terminal is closed; desk lamps by worker. */
  private paint(h: Home, panes: Pane[], night: boolean) {
    const own = panes[0];
    for (const w of h.wins) setRange(w, own === 'dark' ? { tile: 'window', color: '#39415A', glow: 0 } : own === 'busy' ? { tile: 'windowLit', color: '#ffffff', glow: 1 } : { tile: 'window', color: night ? '#4F6088' : '#ffffff', glow: 0 });
    const lamp = (m: Mark, p?: Pane) => setRange(m, p === 'busy' ? { color: '#7FE3F2', glow: 1 } : { color: '#B9BDC4', glow: 0 });
    lamp(h.desk, own);
    h.stalls.forEach((m, i) => lamp(m, panes[i + 1]));
    h.busy = own === 'busy';
    if (!h.busy) for (let k = 0; k < 3; k++) this.smoke.setMatrixAt(h.smoke * 3 + k, ZERO);
  }

  private build(n: HomeNode, shape: string): Home | null {
    const slot = this.smokeFree.pop();
    if (slot === undefined) return null;
    const kit = kitOf(n.district);
    const group = new THREE.Group();
    group.position.set(n.x, 0, n.z);
    this.group.add(group);
    const B = new Blocks();
    const hue = mix(n.hue, ROOFS[n.seed % ROOFS.length], 0.45);
    const roof = mix(hue, '#6B4A3A', 0.1),
      roofDark = mix(hue, '#3A2A22', 0.35),
      shutter = mix(hue, '#ffffff', 0.25);
    const hz = -4.75,
      X = 2.75,
      Z0 = hz - 2.125,
      Z1 = hz + 2.125,
      base = PAD_Y;
    B.box(-3.0, 0, Z0 - 0.25, 3.0, base + 0.375, Z1 + 0.25, kit.base[0], kit.base[1]);
    const wy0 = base + 0.375,
      wy1 = wy0 + 2.75;
    B.box(-X, wy0, Z0, X, wy1, Z1, kit.wall[0], kit.wall[1]);
    for (const sx of [-1, 1]) for (const sz of [Z0, Z1]) B.box(sx * X - 0.1875, wy0, sz - 0.1875, sx * X + 0.1875, wy1, sz + 0.1875, kit.post[0], kit.post[1]);
    B.box(-X - 0.125, wy1 - 0.25, Z0 - 0.125, X + 0.125, wy1, Z1 + 0.125, 'darkwood');
    // five stepped roof courses, the ridge along x, plaster gables under each course
    for (let k = 0; k < 5; k++) {
      const y = wy1 + k * 0.5,
        hd = 2.5 - k * 0.5;
      B.box(-3.0, y, hz - hd, 3.0, y + 0.5, hz + hd, { top: 'roof', pz: 'roof', nz: 'roof', px: 'plaster', nx: 'plaster', bottom: 'darkwood' }, roof, { colors: { px: '#F1E4CC', nx: '#F1E4CC' } });
      for (const sx of [-1, 1]) B.box(sx * 3.0 - (sx < 0 ? 0.1875 : 0), y + 0.375, hz - hd - 0.0625, sx * 3.0 + (sx > 0 ? 0.1875 : 0), y + 0.5625, hz + hd + 0.0625, 'roof', roofDark);
    }
    B.box(-3.25, wy1 + 2.5, hz - 0.3125, 3.25, wy1 + 2.75, hz + 0.3125, 'roof', roofDark);
    const fz = Z1;
    B.box(-0.625, wy0 - 0.0625, fz, 0.625, wy0 + 2.125, fz + 0.0625, 'darkwood');
    B.box(-0.5, wy0, fz + 0.0625, 0.5, wy0 + 2.0, fz + 0.125, { pz: 'door', side: 'darkwood' }, '#ffffff', { fit: true });
    B.box(-0.75, base, fz + 0.25, 0.75, base + 0.125, fz + 0.75, 'brick', '#D8CEBD');
    const wins: Mark[] = [];
    const t = 0.0625;
    for (const cx of [-1.75, 1.75]) {
      const cy = wy0 + 1.625;
      B.box(cx - 0.5625, cy - 0.5625, fz, cx + 0.5625, cy + 0.5625, fz + t, 'darkwood');
      wins.push(B.mark(() => B.box(cx - 0.5, cy - 0.5, fz + t, cx + 0.5, cy + 0.5, fz + 2 * t, 'window', '#ffffff', { faces: ['pz'], fit: true })));
      for (const sx of [-1, 1]) B.box(cx + sx * 0.5625 + (sx < 0 ? -0.3125 : 0), cy - 0.5, fz, cx + sx * 0.5625 + (sx < 0 ? 0 : 0.3125), cy + 0.5, fz + 0.09, 'plank', shutter);
      B.box(cx - 0.625, cy - 0.8125, fz, cx + 0.625, cy - 0.5625, fz + 0.3125, 'darkwood');
      for (let k = 0; k < 4; k++) B.box(cx - 0.47 + k * 0.28, cy - 0.5625, fz + 0.09, cx - 0.31 + k * 0.28, cy - 0.4, fz + 0.25, 'white', ['#E86A5C', '#F2C14E', '#F4A7C0', '#FFFFFF'][k]);
    }
    for (const sx of [1, -1]) {
      const wx = sx * X,
        cy = wy0 + 1.625,
        f = sx > 0 ? 'px' : 'nx';
      B.box(wx - (sx < 0 ? t : 0), cy - 0.5, hz - 0.5, wx + (sx > 0 ? t : 0), cy + 0.5, hz + 0.5, 'darkwood');
      wins.push(B.mark(() => B.box(wx + (sx > 0 ? t : -2 * t), cy - 0.4375, hz - 0.4375, wx + (sx > 0 ? 2 * t : -t), cy + 0.4375, hz + 0.4375, 'window', '#ffffff', { faces: [f], fit: true })));
    }
    // the chimney: smoke rises here while the session is busy
    const cx = 1.5,
      cz = hz - 0.875;
    B.box(cx - 0.3125, wy1 + 0.5, cz - 0.3125, cx + 0.3125, wy1 + 3.25, cz + 0.3125, 'brick', '#B9876A');
    B.box(cx - 0.375, wy1 + 3.25, cz - 0.375, cx + 0.375, wy1 + 3.375, cz + 0.375, 'iron');
    // the porch with the session's desk, two potted shrubs
    B.box(-2.75, 0, -2.5, 2.75, base + 0.125, -0.125, 'plank');
    for (const sx of [-2.4, 2.4]) {
      B.box(sx - 0.25, base + 0.125, -0.95, sx + 0.25, base + 0.5, -0.45, 'brick', '#D98F6C');
      B.box(sx - 0.3125, base + 0.5, -1.0, sx + 0.3125, base + 1.0, -0.375, 'leaf');
      B.box(sx - 0.1875, base + 1.0, -0.8125, sx + 0.1875, base + 1.25, -0.5625, 'leaf', '#CDE8B8');
    }
    B.at(0, base + 0.125, 0);
    const own = desk(B, this.signs, 0, -0.42, 1.75, n.hue);
    // a stall per helper, two rows of four
    B.at(0, base, 0);
    coffeeCorner(B);
    const cards: string[] = [];
    const stalls: Mark[] = [];
    const lot = { x: n.x, z: n.z, pinned: false };
    for (let i = 0; i < n.panes.length - 1; i++) {
      const s = seatAt(lot, i);
      const d = desk(B, this.signs, s.x - n.x, s.z - n.z + 0.68, 1.375, n.hue, n.items[i] || undefined);
      stalls.push(d.glow);
      if (d.card) cards.push(d.card);
    }
    B.at(0, 0, 0);
    // the mailbox: its flag is up while letters wait
    B.box(3.35, 0, 0.45, 3.475, base + 1.0, 0.575, 'darkwood');
    B.box(3.15, base + 1.0, 0.2, 3.65, base + 1.375, 0.95, { side: 'plank', top: 'roof' }, mix(hue, '#ffffff', 0.1));
    if (n.flag) {
      B.box(3.65, base + 1.0, 0.7, 3.7125, base + 1.6, 0.76, 'white', PAL.red);
      B.box(3.65, base + 1.375, 0.76, 3.7125, base + 1.6, 0.95, 'white', PAL.red);
    }
    B.build(group, this.M.solid);
    return { id: n.id, group, shape, wins, desk: own.glow, stalls, cards, smokeAt: new THREE.Vector3(n.x + cx, wy1 + 3.5, n.z + cz), smoke: slot, busy: false };
  }

  private drop(h: Home) {
    h.group.removeFromParent();
    h.group.traverse((o) => (o as THREE.Mesh).isMesh && (o as THREE.Mesh).geometry.dispose());
    for (const c of h.cards) this.signs.cards.give(c);
    for (let k = 0; k < 3; k++) this.smoke.setMatrixAt(h.smoke * 3 + k, ZERO);
    this.smokeFree.push(h.smoke);
  }

  /** Chimney smoke: three grey cubes that rise, grow and fade over each busy home. */
  step(t: number) {
    this.t = t;
    for (const h of this.homes.values()) {
      if (!h.busy) continue;
      for (let k = 0; k < 3; k++) {
        const u = (t * 0.35 + k / 3) % 1,
          s = (0.34 + u * 0.6) * (1 - u * u * 0.7);
        V.set(h.smokeAt.x + Math.sin(u * 3 + k) * 0.3 + u * 0.6, h.smokeAt.y + u * 2.6, h.smokeAt.z - u * 0.3);
        this.smoke.setMatrixAt(h.smoke * 3 + k, M4.compose(V, Q, S.set(s, s, s)));
      }
    }
    this.smoke.instanceMatrix.needsUpdate = true;
  }

  get count() {
    return this.homes.size;
  }

  /** Resident `id`'s home: its meshes and world bounds, for the hover highlight. */
  home(id: string): { meshes: THREE.Mesh[]; box: THREE.Box3 } | null {
    for (const h of this.homes.values())
      if (h.id === id) {
        const meshes: THREE.Mesh[] = [];
        h.group.traverse((o) => (o as THREE.Mesh).isMesh && meshes.push(o as THREE.Mesh));
        return { meshes, box: new THREE.Box3().setFromObject(h.group) };
      }
    return null;
  }

  /** Every home mesh, for the light field. */
  meshes(): THREE.Mesh[] {
    const out: THREE.Mesh[] = [];
    for (const h of this.homes.values()) h.group.traverse((o) => (o as THREE.Mesh).isMesh && out.push(o as THREE.Mesh));
    return out;
  }

  /** The middle of every lit window of a busy home, a little out from its face, in world space. */
  litWindows(): THREE.Vector3[] {
    const out: THREE.Vector3[] = [];
    for (const h of this.homes.values()) if (h.busy) for (const w of h.wins) out.push(markCentre(w).add(h.group.position));
    return out;
  }

  dispose() {
    for (const h of this.homes.values()) this.drop(h);
    this.homes.clear();
    this.smoke.geometry.dispose();
    this.smoke.dispose();
  }
}

/** The middle of a marked range, pushed 25 cm out of its face, in its geometry's frame. */
export function markCentre(m: Mark): THREE.Vector3 {
  const c = new THREE.Vector3();
  if (!m.geo) return c;
  const p = m.geo.attributes.position as THREE.BufferAttribute,
    n = m.geo.attributes.normal as THREE.BufferAttribute;
  for (let i = m.start; i < m.end; i++) c.set(c.x + p.getX(i), c.y + p.getY(i), c.z + p.getZ(i));
  c.divideScalar(Math.max(1, m.end - m.start));
  return c.add(new THREE.Vector3(n.getX(m.start), n.getY(m.start), n.getZ(m.start)).normalize().multiplyScalar(0.25));
}
