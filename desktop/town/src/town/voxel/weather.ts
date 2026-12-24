// Weather in blocks, only where there is real trouble: a heap of grey cloud boxes with box raindrops and square
// splashes over a district whose CI stopped, and dark heaps, rain and a stair-step bolt over the whole island
// while builders wait for disk. Clouds merge into one mesh; drops and splashes are an instanced draw each.
import * as THREE from 'three';
import { islandCentreZ, type TownLayout } from '../layout';
import type { TownModel } from '../model';
import { Blocks, type VoxelMaterials } from './blocks';
import type { VoxelUniforms } from './shader';
import { rng } from './world';

const CLOUD = { ci: ['#8A919C', '#7C838E', '#9BA2AC'], storm: ['#59606C', '#4C525D', '#666D79'] };
const q = (v: number) => Math.round(v * 2) / 2;
/** The bolt shows for this long every seven seconds. */
const BOLT_S = 0.16;

/** Rain falls in the vertex shader: each drop keeps its start and speed, the GPU works out where it is now. */
export function rainMat(U: VoxelUniforms, top: number) {
  return new THREE.ShaderMaterial({
    uniforms: { uTime: U.time, uTop: { value: top }, uCol: { value: new THREE.Color('#CFE0EE') }, uA: { value: 0.5 } },
    vertexShader: /* glsl */ `attribute vec4 aDrop; uniform float uTime; uniform float uTop;
    void main() { float y = mod(aDrop.y - aDrop.w * uTime, uTop) + 0.3; gl_Position = projectionMatrix * viewMatrix * vec4(position + vec3(aDrop.x, y, aDrop.z), 1.0); }`,
    fragmentShader: /* glsl */ `uniform vec3 uCol; uniform float uA; void main() { gl_FragColor = vec4(uCol, uA);
    #include <colorspace_fragment>
  }`,
    transparent: true,
    depthWrite: false,
  });
}

/** Square splashes that grow in three steps and start again. */
export function splashMat(U: VoxelUniforms) {
  return new THREE.ShaderMaterial({
    uniforms: { uTime: U.time, uCol: { value: new THREE.Color('#E8F1F8') } },
    vertexShader: /* glsl */ `attribute vec3 aRip; uniform float uTime;
    void main() { float u = fract(aRip.z + uTime * 1.6); float s = 0.3 + floor(u * 3.0) * 0.2; gl_Position = projectionMatrix * viewMatrix * vec4(position * vec3(s, 1.0, s) + vec3(aRip.x, 0.22, aRip.y), 1.0); }`,
    fragmentShader: /* glsl */ `uniform vec3 uCol; void main() { gl_FragColor = vec4(uCol, 0.6);
    #include <colorspace_fragment>
  }`,
    transparent: true,
    depthWrite: false,
  });
}

export class VoxelWeather {
  readonly group = new THREE.Group();
  private key = '';
  private showers = 0;
  private bolt: THREE.Mesh | null = null;
  private dropGeo = new THREE.BoxGeometry(0.06, 0.7, 0.06);
  private splashGeo: THREE.BufferGeometry;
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
    if (heaps.vertices)
      for (const m of heaps.build(this.group, this.M.cloud, { cast: false, recv: false })) {
        m.renderOrder = 3;
        // the clouds' depth first, so the see-through pass shows only the outer shell, never the boxes inside
        const d = new THREE.Mesh(m.geometry, this.M.cloudDepth);
        d.renderOrder = 2;
        d.raycast = () => {};
        m.add(d);
      }
  }

  private shower(cx: number, cz: number, rx: number, rz: number, top: number, n: number) {
    const r = rng(Math.floor(Math.abs(cx * 31 + cz * 17)) + 1);
    const g = new THREE.InstancedBufferGeometry();
    g.index = this.dropGeo.index;
    g.setAttribute('position', this.dropGeo.attributes.position);
    const a = new Float32Array(n * 4);
    for (let i = 0; i < n; i++) a.set([Math.round((cx + (r() - 0.5) * 2 * rx) * 8) / 8, r() * top, Math.round((cz + (r() - 0.5) * 2 * rz) * 8) / 8, 16 + r() * 5], i * 4);
    g.setAttribute('aDrop', new THREE.InstancedBufferAttribute(a, 4));
    g.instanceCount = n;
    const drops = new THREE.Mesh(g, rainMat(this.M.U, top));
    // where it lands: a darker wet square and small square splashes, so the rain reads as reaching the street
    const wb = new Blocks();
    wb.box(cx - rx * 1.05, 0.2, cz - rz * 1.05, cx + rx * 1.05, 0.201, cz + rz * 1.05, 'white', '#ffffff', { faces: ['py'] });
    const wet = new THREE.Mesh(wb.geometry(), this.wetMat);
    const rn = Math.min(700, Math.round(n / 4)),
      sg = new THREE.InstancedBufferGeometry();
    sg.index = this.splashGeo.index;
    sg.setAttribute('position', this.splashGeo.attributes.position);
    const ra = new Float32Array(rn * 3);
    for (let i = 0; i < rn; i++) ra.set([cx + (r() - 0.5) * 2 * rx, cz + (r() - 0.5) * 2 * rz, r()], i * 3);
    sg.setAttribute('aRip', new THREE.InstancedBufferAttribute(ra, 3));
    sg.instanceCount = rn;
    const splashes = new THREE.Mesh(sg, splashMat(this.M.U));
    for (const o of [drops, splashes, wet]) {
      o.frustumCulled = false;
      o.raycast = () => {};
      o.userData.own = true;
      this.group.add(o);
    }
    this.showers++;
  }

  get raining() {
    return this.showers > 0;
  }

  /** At time `t`: the bolt shows for a moment every seven seconds and the flash lifts every material with it. */
  step(t: number, _dt: number, night: boolean) {
    if (!this.bolt) return;
    const on = t % 7 < BOLT_S;
    this.bolt.visible = on;
    this.M.U.flash.value = on ? (night ? 0.75 : 1.0) : 0;
  }

  /** Clouds thin out from far away, so the town shows through. */
  setDistance(d: number) {
    this.M.cloud.opacity = d > 100 ? 0.72 : 0.92;
  }

  private clear() {
    for (const o of [...this.group.children]) {
      const m = o as THREE.Mesh;
      // shared index and position buffers belong to the drop and splash shapes
      if (m.userData.own && m.geometry instanceof THREE.InstancedBufferGeometry) {
        m.geometry.index = null;
        m.geometry.deleteAttribute('position');
      }
      m.geometry?.dispose();
      if (m.material instanceof THREE.ShaderMaterial) m.material.dispose();
    }
    this.group.clear();
    this.showers = 0;
    this.bolt = null;
    this.M.U.flash.value = 0;
  }

  dispose() {
    this.clear();
    this.dropGeo.dispose();
    this.splashGeo.dispose();
    this.wetMat.dispose();
  }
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
