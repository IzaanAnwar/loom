// Weather only where there is real trouble: a rain cloud over a district whose CI stopped, and a storm over the
// whole town while builders wait for disk. Clouds are baked; the rain is one instanced draw per shower.
import * as THREE from 'three';
import { bake } from '../bake';
import { put, rng, type TownKit } from './kit';
import { islandCentreZ, type TownLayout } from './layout';
import type { TownModel } from './model';

interface Shower {
  rain: THREE.InstancedMesh;
  drops: { x: number; y: number; z: number; v: number }[];
  top: number;
}

const M4 = new THREE.Matrix4();
const TILT = new THREE.Quaternion().setFromEuler(new THREE.Euler(0.12, 0, 0.06));
const ONE = new THREE.Vector3(1, 1, 1);
const P = new THREE.Vector3();

export class Weather {
  readonly group = new THREE.Group();
  private key = '';
  private baked: THREE.Mesh[] = [];
  private showers: Shower[] = [];
  private drop = new THREE.BoxGeometry(0.045, 1.6, 0.045);
  private wet = new THREE.MeshBasicMaterial({ color: '#2E3B4A', transparent: true, opacity: 0.16, depthWrite: false });
  private circle = new THREE.CircleGeometry(1, 40).rotateX(-Math.PI / 2);
  storm = false;

  constructor(private readonly k: TownKit) {}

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
    const sky = new THREE.Group();
    for (const d of ci) {
      cloud(this.k, sky, d.x + 6.5, 8.6, d.z + 3.5, 1.05);
      cloud(this.k, sky, d.x + 11, 9.2, d.z + 5, 0.85);
      this.shower(d.x + 8, d.z + 1.5, 6, 6, 8, 340);
    }
    if (storm) {
      const r = rng(9),
        cz = islandCentreZ(lay);
      for (let i = 0; i < 15; i++) {
        const x = -lay.halfW * 0.9 + (i % 5) * ((lay.halfW * 1.8) / 4) + r() * 8,
          z = cz - lay.halfD * 0.9 + Math.floor(i / 5) * lay.halfD * 0.65 + r() * 8;
        cloud(this.k, sky, x, 25 + r() * 4, z, 1.6 + r() * 0.6);
      }
      this.shower(0, cz, lay.halfW * 0.95, lay.halfD * 0.95, 24, 3200);
    }
    this.baked = bake(sky);
    for (const m of this.baked) this.group.add(m);
  }

  private shower(cx: number, cz: number, rx: number, rz: number, top: number, n: number) {
    const rain = new THREE.InstancedMesh(this.drop, this.k.M.rain, n);
    rain.frustumCulled = false;
    const r = rng(Math.floor(Math.abs(cx * 31 + cz * 17)) + 1);
    const drops = Array.from({ length: n }, () => ({ x: cx + (r() - 0.5) * 2 * rx, z: cz + (r() - 0.5) * 2 * rz, y: r() * top, v: 18 + r() * 6 }));
    const wet = new THREE.Mesh(this.circle, this.wet);
    wet.position.set(cx, 0.13, cz);
    wet.scale.set(rx * 1.05, 1, rz * 1.05);
    this.group.add(rain, wet);
    const s = { rain, drops, top };
    this.showers.push(s);
    step(s, 0);
  }

  get raining() {
    return this.showers.length > 0;
  }

  /** Lets the rain fall `dt` seconds. */
  step(_t: number, dt: number) {
    for (const s of this.showers) step(s, dt);
  }

  /** Storm clouds thin out from far away, so the town shows through. */
  setDistance(d: number) {
    const m = this.k.M.stormCloud;
    m.transparent = true;
    m.depthWrite = false;
    m.opacity = d > 100 ? 0.62 : 0.9;
  }

  private clear() {
    for (const m of this.baked) m.geometry.dispose();
    this.baked = [];
    for (const s of this.showers) s.rain.dispose();
    this.showers = [];
    this.group.clear();
  }

  dispose() {
    this.clear();
    this.drop.dispose();
    this.circle.dispose();
    this.wet.dispose();
  }
}

function step(s: Shower, dt: number) {
  s.drops.forEach((d, i) => {
    d.y -= d.v * dt;
    if (d.y < 0.2) d.y += s.top;
    s.rain.setMatrixAt(i, M4.compose(P.set(d.x, d.y, d.z), TILT, ONE));
  });
  s.rain.instanceMatrix.needsUpdate = true;
}

function cloud(k: TownKit, parent: THREE.Object3D, x: number, y: number, z: number, s: number) {
  const g = new THREE.Group();
  g.position.set(x, y, z);
  g.scale.setScalar(s);
  parent.add(g);
  const r = rng(Math.floor(Math.abs(x * 13 + z * 7)) + 3);
  for (let i = 0; i < 9; i++) {
    const a = r() * Math.PI * 2,
      d = r() * 2.4;
    put(g, k.G.ico, k.M.stormCloud, Math.cos(a) * d * 1.4, (r() - 0.3) * 0.8, Math.sin(a) * d, 2.2 + r() * 1.6, 1.5 + r() * 0.9, 2.0 + r() * 1.4, r() * 3, true, false);
  }
}
