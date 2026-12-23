// Residents at district distance: one small chibi each, drawn as instances (body, head, hair: three draws for
// the whole town). A seated resident sits lower than one standing at a door; colours come from its home's hue
// and its look seed.
import * as THREE from 'three';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';
import type { ResidentNode } from './spec';

const SKINS = ['#F3D2B8', '#E8B996', '#C98E68', '#9C6644', '#6F4A33'];
const HAIRS = ['#2B2118', '#5A3B26', '#A0522D', '#D9B26A', '#1D1D24', '#7A7A82', '#C2412D'];
const SEATED = new Set(['type', 'lean', 'sleep']);
const SCALE = { session: 1.75, helper: 1.45 };

function tinted(geo: THREE.BufferGeometry, hex: string) {
  const c = new THREE.Color(hex),
    n = geo.attributes.position.count,
    a = new Float32Array(n * 3);
  for (let i = 0; i < n; i++) a.set([c.r, c.g, c.b], i * 3);
  geo.setAttribute('color', new THREE.BufferAttribute(a, 3));
  return geo;
}

function shapes() {
  const body = mergeGeometries([
    tinted(new THREE.CapsuleGeometry(0.22, 0.24, 2, 8).translate(0, 0.62, 0), '#ffffff'),
    tinted(new THREE.CylinderGeometry(0.09, 0.08, 0.42, 6).translate(-0.11, 0.2, 0), '#6A7186'),
    tinted(new THREE.CylinderGeometry(0.09, 0.08, 0.42, 6).translate(0.11, 0.2, 0), '#6A7186'),
  ])!;
  // a figure is seen from 25 m and more: about 400 triangles is plenty
  const head = new THREE.SphereGeometry(0.33, 10, 7).translate(0, 1.25, 0);
  const hair = new THREE.SphereGeometry(0.35, 10, 4, 0, Math.PI * 2, 0, Math.PI * 0.55).rotateX(-0.25).translate(0, 1.29, -0.02);
  return { body, head, hair };
}

const M4 = new THREE.Matrix4();
const Q = new THREE.Quaternion();
const V = new THREE.Vector3();
const S = new THREE.Vector3();
const UP = new THREE.Vector3(0, 1, 0);
const C = new THREE.Color();

export class Figures {
  readonly group = new THREE.Group();
  private parts: THREE.InstancedMesh[];
  private geos: THREE.BufferGeometry[];
  private mats: THREE.Material[];

  constructor(capacity: number) {
    const { body, head, hair } = shapes();
    this.geos = [body, head, hair];
    this.mats = [
      new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.62 }),
      new THREE.MeshStandardMaterial({ color: '#ffffff', roughness: 0.6 }),
      new THREE.MeshStandardMaterial({ color: '#ffffff', roughness: 0.8 }),
    ];
    this.parts = this.geos.map((g, i) => {
      const im = new THREE.InstancedMesh(g, this.mats[i], Math.max(1, capacity));
      im.count = 0;
      im.castShadow = true;
      im.frustumCulled = false;
      this.group.add(im);
      return im;
    });
  }

  /** Draws every district-tier resident of `nodes`. */
  sync(nodes: Iterable<ResidentNode>) {
    let n = 0;
    const [body, head, hair] = this.parts;
    for (const r of nodes) {
      if (r.lod !== 1 || n >= body.instanceMatrix.count) continue;
      const s = SCALE[r.kind];
      const sit = SEATED.has(r.pose) ? -0.28 : 0;
      M4.compose(V.set(r.x, sit * s + (SEATED.has(r.pose) ? 0.3 : 0), r.z), Q.setFromAxisAngle(UP, r.yaw), S.set(s, s, s));
      for (const p of this.parts) p.setMatrixAt(n, M4);
      body.setColorAt(n, C.set(r.hue));
      head.setColorAt(n, C.set(SKINS[r.seed % SKINS.length]));
      hair.setColorAt(n, C.set(HAIRS[(r.seed >>> 3) % HAIRS.length]));
      n++;
    }
    for (const p of this.parts) {
      p.count = n;
      p.instanceMatrix.needsUpdate = true;
      if (p.instanceColor) p.instanceColor.needsUpdate = true;
    }
  }

  dispose() {
    for (const p of this.parts) p.dispose();
    for (const g of this.geos) g.dispose();
    for (const m of this.mats) m.dispose();
  }
}
