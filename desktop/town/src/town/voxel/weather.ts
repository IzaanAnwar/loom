// Weather in blocks, only where there is real trouble: a heap of grey cloud boxes with box raindrops and square
// splashes over a district whose CI stopped, and dark heaps, rain and a stair-step bolt over the whole island
// while builders wait for disk. Clouds merge into one mesh; drops and splashes are an instanced draw each.
import * as THREE from 'three';
import { islandCentreZ, type TownLayout } from '../layout';
import type { TownModel } from '../model';
import { Blocks, type VoxelMaterials } from './blocks';
import { rng } from './world';

const CLOUD = { ci: ['#8A919C', '#7C838E', '#9BA2AC'], storm: ['#59606C', '#4C525D', '#666D79'] };
const M4 = new THREE.Matrix4(),
  Q = new THREE.Quaternion(),
  V = new THREE.Vector3(),
  S = new THREE.Vector3();
const q = (v: number) => Math.round(v * 2) / 2;

interface Shower {
  drops: THREE.InstancedMesh;
  splashes: THREE.InstancedMesh;
  falling: { x: number; y: number; z: number; v: number }[];
  ripples: { x: number; z: number; u: number }[];
  top: number;
}

export class VoxelWeather {
  readonly group = new THREE.Group();
  private key = '';
  private showers: Shower[] = [];
  private clouds: THREE.Mesh[] = [];
  private bolt: THREE.Mesh | null = null;
  private t = 0;
  private dropGeo = new THREE.BoxGeometry(0.06, 0.7, 0.06);
  private splashGeo: THREE.BufferGeometry;
  readonly rainMat = new THREE.MeshBasicMaterial({ color: '#D6E6F2', transparent: true, opacity: 0.55, depthWrite: false });
  readonly splashMat = new THREE.MeshBasicMaterial({ color: '#E8F1F8', transparent: true, opacity: 0.6, depthWrite: false });
  private wetMat = new THREE.MeshBasicMaterial({ color: '#2E3B4A', transparent: true, opacity: 0.18, depthWrite: false });
  storm = false;

  constructor(private readonly M: VoxelMaterials) {
    const b = new Blocks();
    for (const [a, c, d, e] of [[-0.25, -0.25, 0.25, -0.19], [-0.25, 0.19, 0.25, 0.25], [-0.25, -0.19, -0.19, 0.19], [0.19, -0.19, 0.25, 0.19]]) b.box(a, 0, c, d, 0.02, e, 'white');
    this.splashGeo = b.geometry();
  }

  /** Brings the sky to the roadblocks loom reports. */
  sync(model: TownModel, lay: TownLayout) {
    const blocks = [...model.blocks.values()];
    const storm = blocks.some((b) => b.kind === 'disk' && b.severity === 'stops');
    const ci = storm ? [] : blocks.filter((b) => b.kind === 'ci' && b.district && model.districts.has(b.district)).map((b) => model.districts.get(b.district!)!);
    const key = JSON.stringify([storm, ci.map((d) => [d.id, d.x, d.z]), lay.halfW, lay.halfD]);
    if (key === this.key) return;
    this.key = key;
    this.clear();
    this.storm = storm;
    const heaps = new Blocks();
    for (const d of ci) {
      cloud(heaps, d.x + 6.5, 9.0, d.z + 3.5, 1.0, CLOUD.ci);
      cloud(heaps, d.x + 11, 9.6, d.z + 5, 0.8, CLOUD.ci);
      this.shower(d.x + 8, d.z + 1.5, 6, 6, 8.4, 380);
    }
    if (storm) {
      const r = rng(9),
        cz = islandCentreZ(lay);
      for (let i = 0; i < 15; i++) {
        const x = -lay.halfW * 0.9 + (i % 5) * ((lay.halfW * 1.8) / 4) + r() * 8,
          z = cz - lay.halfD * 0.9 + Math.floor(i / 5) * lay.halfD * 0.65 + r() * 8;
        // the owner's house stays clear
        if (Math.abs(x) < 18 && Math.abs(z + 10) < 20) continue;
        cloud(heaps, x, 25 + r() * 4, z, 1.6 + r() * 0.6, CLOUD.storm);
      }
      this.shower(0, cz, lay.halfW * 0.95, lay.halfD * 0.95, 24, 3400);
      this.bolt = lightning(this.M, -22, 24, -6);
      this.group.add(this.bolt);
    }
    if (heaps.vertices) for (const m of heaps.build(this.group, this.M.cloud, { cast: true, recv: false })) (m.renderOrder = 3), this.clouds.push(m);
  }

  private shower(cx: number, cz: number, rx: number, rz: number, top: number, n: number) {
    const r = rng(Math.floor(Math.abs(cx * 31 + cz * 17)) + 1);
    const drops = new THREE.InstancedMesh(this.dropGeo, this.rainMat, n);
    const falling = Array.from({ length: n }, () => ({ x: Math.round((cx + (r() - 0.5) * 2 * rx) * 8) / 8, z: Math.round((cz + (r() - 0.5) * 2 * rz) * 8) / 8, y: r() * top, v: 16 + r() * 5 }));
    // where it lands: a darker wet square and small square splashes, so the rain reads as reaching the street
    const wb = new Blocks();
    wb.box(cx - rx * 1.05, 0.2, cz - rz * 1.05, cx + rx * 1.05, 0.201, cz + rz * 1.05, 'white', '#ffffff', { faces: ['py'] });
    const wet = new THREE.Mesh(wb.geometry(), this.wetMat);
    const rn = Math.min(700, Math.round(n / 4));
    const splashes = new THREE.InstancedMesh(this.splashGeo, this.splashMat, rn);
    const ripples = Array.from({ length: rn }, () => ({ x: cx + (r() - 0.5) * 2 * rx, z: cz + (r() - 0.5) * 2 * rz, u: r() }));
    for (const o of [drops, splashes, wet]) {
      o.frustumCulled = false;
      o.raycast = () => {};
      this.group.add(o);
    }
    const s = { drops, splashes, falling, ripples, top };
    this.showers.push(s);
    stepShower(s, 0);
  }

  get raining() {
    return this.showers.length > 0;
  }

  /** Lets the rain fall `dt` seconds; the bolt flashes for a moment every seven. */
  step(dt: number) {
    this.t += dt;
    for (const s of this.showers) stepShower(s, dt);
    if (this.bolt) this.bolt.visible = this.t % 7 < 0.16;
  }

  /** Clouds thin out from far away, so the town shows through. */
  setDistance(d: number) {
    this.M.cloud.opacity = d > 100 ? 0.66 : 0.94;
    this.M.cloud.depthWrite = d <= 100;
  }

  private clear() {
    for (const o of [...this.group.children]) {
      const m = o as THREE.Mesh;
      if (m.geometry !== this.dropGeo && m.geometry !== this.splashGeo) m.geometry?.dispose();
      if (m instanceof THREE.InstancedMesh) m.dispose();
    }
    this.group.clear();
    this.showers = [];
    this.clouds = [];
    this.bolt = null;
  }

  dispose() {
    this.clear();
    this.dropGeo.dispose();
    this.splashGeo.dispose();
    for (const m of [this.rainMat, this.splashMat, this.wetMat]) m.dispose();
  }
}

function stepShower(s: Shower, dt: number) {
  s.falling.forEach((d, i) => {
    d.y -= d.v * dt;
    if (d.y < 0.3) d.y += s.top;
    s.drops.setMatrixAt(i, M4.makeTranslation(d.x, d.y, d.z));
  });
  s.drops.instanceMatrix.needsUpdate = true;
  s.ripples.forEach((p, i) => {
    p.u = (p.u + dt * 1.6) % 1;
    const k = 0.3 + Math.floor(p.u * 3) * 0.2;
    s.splashes.setMatrixAt(i, M4.compose(V.set(p.x, 0.22, p.z), Q, S.set(k, 1, k)));
  });
  s.splashes.instanceMatrix.needsUpdate = true;
}

/** A heap of blocks: a wide flat base, rounded by smaller blocks above and at its ends. */
function cloud(B: Blocks, x: number, y: number, z: number, s: number, cols: string[]) {
  const r = rng(Math.floor(Math.abs(x * 13 + z * 7)) + 3);
  B.at(x, y, z);
  B.box(q(-3.5 * s), 0, q(-2 * s), q(3.5 * s), q(1.0 * s) || 0.5, q(2 * s), 'white', cols[0]);
  for (let i = 0; i < 7; i++) {
    const cx = q((r() - 0.5) * 6 * s),
      cz = q((r() - 0.5) * 3 * s),
      w = q((1.5 + r() * 2.0) * s),
      d = q((1.5 + r() * 1.5) * s),
      hy = q((0.5 + r() * 1.2) * s);
    B.box(cx - w / 2, q(0.5 * s), cz - d / 2, cx + w / 2, q(0.5 * s) + hy + 0.5, cz + d / 2, 'white', cols[i % 3]);
  }
  B.at(0, 0, 0);
}

/** Lightning as a stair of blocks: drop, jog, drop. */
function lightning(M: VoxelMaterials, x: number, y: number, z: number): THREE.Mesh {
  const B = new Blocks(),
    r = rng(17);
  let px = x,
    py = y;
  for (let i = 0; i < 14 && py >= 1; i++) {
    const len = 1.6 + r() * 1.6,
      jog = (r() < 0.5 ? -1 : 1) * (0.4 + r() * 0.6),
      t = 0.11;
    B.box(px - t, py - len, z - t, px + t, py, z + t, 'glow', '#FFF8D8', { glow: 1, ao: 1 });
    py -= len;
    B.box(Math.min(px, px + jog) - t, py - t, z - t, Math.max(px, px + jog) + t, py + t, z + t, 'glow', '#FFF8D8', { glow: 1, ao: 1 });
    px += jog;
  }
  const m = new THREE.Mesh(B.geometry(), M.solid);
  m.castShadow = m.receiveShadow = false;
  m.visible = false;
  return m;
}
