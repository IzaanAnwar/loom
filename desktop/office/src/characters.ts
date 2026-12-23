// Chibi characters from primitives: a merged, vertex-coloured head (with hair, blush and smile), torso, arms
// and legs, sharing geometry across everyone with the same look. Each character has its own material so it
// can fade, and DOM labels (name tag, speech bubble, "!", Zzz) pinned over its head.
import * as THREE from 'three';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';
import { CSS2DObject } from 'three/addons/renderers/CSS2DRenderer.js';
import { addMesh, type Kit } from './materials';
import type { Look } from './look';

function tint(geo: THREE.BufferGeometry, hex: string): THREE.BufferGeometry {
  const c = new THREE.Color(hex),
    n = geo.attributes.position.count,
    a = new Float32Array(n * 3);
  for (let i = 0; i < n; i++) {
    a[i * 3] = c.r;
    a[i * 3 + 1] = c.g;
    a[i * 3 + 2] = c.b;
  }
  geo.setAttribute('color', new THREE.BufferAttribute(a, 3));
  return geo;
}

/** Built-in geometries are all indexed with uvs, so their tinted copies merge. */
const merge = (parts: THREE.BufferGeometry[]) => mergeGeometries(parts)!;
const cap = (r: number, cover: number, tilt: number) => new THREE.SphereGeometry(r, 22, 12, 0, Math.PI * 2, 0, Math.PI * cover).rotateX(tilt);

function hairParts(look: Look): THREE.BufferGeometry[] {
  const p: THREE.BufferGeometry[] = [],
    hair = look.hair,
    st = look.hat ? 'cap' : look.style;
  if (st === 'cap' || st === 'bun' || st === 'spiky' || st === 'ponytail') p.push(tint(cap(0.25, 0.52, -0.42).translate(0, 0.025, -0.01), hair));
  if (st === 'bun') p.push(tint(new THREE.SphereGeometry(0.105, 14, 10).translate(0, 0.2, -0.15), hair));
  if (st === 'ponytail') p.push(tint(new THREE.CapsuleGeometry(0.065, 0.2, 4, 10).rotateX(0.5).translate(0, -0.02, -0.27), hair));
  if (st === 'spiky')
    for (let i = 0; i < 6; i++) {
      const a = (i / 6) * Math.PI * 2;
      p.push(tint(new THREE.ConeGeometry(0.07, 0.17, 6).rotateX(-0.5).rotateY(a).translate(Math.sin(a) * 0.1, 0.24, Math.cos(a) * 0.1 - 0.03), hair));
    }
  if (st === 'bob') p.push(tint(cap(0.262, 0.62, -0.6).translate(0, 0.012, -0.02), hair));
  if (st === 'beanie')
    p.push(
      tint(cap(0.262, 0.5, -0.25).translate(0, 0.035, -0.005), look.accent),
      tint(new THREE.TorusGeometry(0.235, 0.035, 8, 24).rotateX(Math.PI / 2 - 0.25).translate(0, 0.07, 0), look.accent),
      tint(new THREE.SphereGeometry(0.075, 10, 8).translate(0, 0.3, -0.06), '#FFFFFF'),
    );
  if (look.hat === 'hardhat')
    p.push(
      tint(cap(0.27, 0.5, -0.12).translate(0, 0.05, 0), '#F2C14E'),
      tint(new THREE.CylinderGeometry(0.33, 0.33, 0.025, 24).translate(0, 0.06, 0.04), '#E8B23C'),
      tint(new THREE.BoxGeometry(0.05, 0.05, 0.42).translate(0, 0.31, 0), '#E8B23C'),
    );
  if (look.hat === 'beret')
    p.push(
      tint(new THREE.SphereGeometry(0.27, 18, 10).scale(1.05, 0.32, 1.05).rotateZ(0.28).translate(0.04, 0.21, -0.01), '#C8463D'),
      tint(new THREE.CylinderGeometry(0.015, 0.015, 0.06).translate(0, 0.31, -0.01), '#C8463D'),
    );
  if (look.accessory === 'glasses') {
    for (const x of [-0.09, 0.09]) p.push(tint(new THREE.TorusGeometry(0.062, 0.013, 6, 18).translate(x, 0.012, 0.226), '#26262B'));
    p.push(tint(new THREE.BoxGeometry(0.06, 0.014, 0.014).translate(0, 0.02, 0.236), '#26262B'));
  }
  if (look.accessory === 'headphones') {
    p.push(tint(new THREE.TorusGeometry(0.262, 0.024, 6, 24, Math.PI).translate(0, 0.02, -0.01), '#2E3440'));
    for (const x of [-0.25, 0.25]) p.push(tint(new THREE.CylinderGeometry(0.08, 0.08, 0.07, 14).rotateZ(Math.PI / 2).translate(x, -0.01, -0.01), look.accent));
  }
  return p;
}

interface Parts {
  head: THREE.BufferGeometry;
  torso: THREE.BufferGeometry;
  arm: THREE.BufferGeometry;
  thigh: THREE.BufferGeometry;
  shin: THREE.BufferGeometry;
}

/** Geometry for everyone who looks the same, built once per page. */
export class RigCache {
  private parts = new Map<string, Parts>();
  readonly eyes = merge(
    [-0.085, 0.085].flatMap((x) => [
      tint(new THREE.SphereGeometry(0.04, 10, 8).scale(0.85, 1.15, 0.5).translate(x, 0, 0.212), '#1B1B20'),
      tint(new THREE.SphereGeometry(0.012, 6, 4).translate(x + 0.012, 0.018, 0.232), '#FFFFFF'),
    ]),
  );

  of(look: Look): Parts {
    const key = JSON.stringify(look);
    const hit = this.parts.get(key);
    if (hit) return hit;
    const blush = (x: number) => tint(new THREE.SphereGeometry(0.045, 8, 6).scale(1, 0.55, 0.4).translate(x, -0.075, 0.18), '#F29A9A');
    const head = merge([
      tint(new THREE.SphereGeometry(0.235, 22, 16), look.skin),
      ...hairParts(look),
      blush(-0.15),
      blush(0.15),
      tint(new THREE.TorusGeometry(0.05, 0.012, 5, 10, Math.PI).rotateZ(Math.PI).translate(0, -0.08, 0.214), '#6B3B32'),
    ]);
    const torsoParts = [
      tint(new THREE.CapsuleGeometry(0.22, 0.24, 6, 16).translate(0, 0.36, 0), look.shirt),
      tint(new THREE.CylinderGeometry(0.226, 0.226, 0.07, 16).translate(0, 0.17, 0), '#2E3440'),
    ];
    if (look.accessory === 'scarf')
      torsoParts.push(
        tint(new THREE.TorusGeometry(0.17, 0.065, 8, 20).rotateX(Math.PI / 2).translate(0, 0.66, 0.01), look.accent),
        tint(new THREE.BoxGeometry(0.1, 0.24, 0.05).rotateZ(0.15).translate(0.08, 0.5, 0.2), look.accent),
      );
    const parts: Parts = {
      head,
      torso: merge(torsoParts),
      arm: merge([tint(new THREE.CapsuleGeometry(0.068, 0.22, 4, 10).translate(0, -0.17, 0), look.shirt), tint(new THREE.SphereGeometry(0.075, 10, 8).translate(0, -0.37, 0), look.skin)]),
      thigh: merge([tint(new THREE.CapsuleGeometry(0.09, 0.16, 4, 10).translate(0, -0.15, 0), '#3B4257')]),
      shin: merge([
        tint(new THREE.CapsuleGeometry(0.085, 0.14, 4, 10).translate(0, -0.13, 0), '#3B4257'),
        tint(new THREE.SphereGeometry(0.1, 10, 8).scale(0.9, 0.55, 1.35).translate(0, -0.29, 0.04), '#2A2A30'),
      ]),
    };
    this.parts.set(key, parts);
    return parts;
  }

  dispose() {
    for (const p of this.parts.values()) for (const g of Object.values(p)) g.dispose();
    this.eyes.dispose();
  }
}

/** The kind's prop, carried in the left hand: a hammer, a magnifier, a tablet or a book. */
function prop(kit: Kit, kind: string): THREE.Group {
  const { G, M } = kit;
  const g = new THREE.Group();
  if (kind === 'builder') {
    addMesh(g, G.cyl, M.hammer, 0, -0.08, 0, 0.035, 0.32, 0.035);
    addMesh(g, G.box, M.steel, 0, 0.08, 0, 0.17, 0.07, 0.07);
  } else if (kind === 'reviewer') {
    const ring = new THREE.Mesh(new THREE.TorusGeometry(0.075, 0.016, 8, 20), M.gold);
    ring.position.y = 0.1;
    g.add(ring);
    const lens = new THREE.Mesh(new THREE.CircleGeometry(0.07, 20), M.lens);
    lens.position.y = 0.1;
    g.add(lens);
    addMesh(g, G.cyl, M.hammer, 0, -0.04, 0, 0.03, 0.15, 0.03);
  } else if (kind === 'designer') {
    addMesh(g, G.box, M.tablet, 0, 0.05, 0, 0.2, 0.27, 0.018);
    addMesh(g, G.vplane, M.tabletScreen, 0, 0.05, 0.011, 0.17, 0.23, 1, 0, false, false);
  } else {
    addMesh(g, G.box, M.book[1], 0, 0.04, 0, 0.17, 0.23, 0.05);
    addMesh(g, G.box, M.white, 0.012, 0.04, 0, 0.15, 0.21, 0.045);
  }
  g.traverse((o) => {
    if (o instanceof THREE.Mesh) o.castShadow = true;
  });
  return g;
}

export interface Labels {
  tag: HTMLDivElement;
  bubble: HTMLDivElement;
  bang: HTMLDivElement;
  zzz: HTMLDivElement;
  objects: CSS2DObject[];
}

export interface Rig {
  root: THREE.Group;
  body: THREE.Group;
  torso: THREE.Group;
  head: THREE.Group;
  armL: THREE.Group;
  armR: THREE.Group;
  legL: { t: THREE.Group; k: THREE.Group };
  legR: { t: THREE.Group; k: THREE.Group };
  eyes: THREE.Mesh;
  meshes: THREE.Mesh[];
  mat: THREE.MeshStandardMaterial;
  carryShadow: THREE.Mesh;
  carryMat: THREE.MeshBasicMaterial;
  scale: number;
  labels: Labels;
  outline: THREE.Mesh[] | null;
}

function label(cls: string, html = ''): [HTMLDivElement, CSS2DObject] {
  const el = document.createElement('div');
  el.className = cls;
  el.innerHTML = html;
  return [el, new CSS2DObject(el)];
}

/** A character rig for `look`; helpers (`kind` set) are smaller and carry their kind's prop. */
export function makeRig(kit: Kit, cache: RigCache, look: Look, kind?: string): Rig {
  const parts = cache.of(look);
  const mat = new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.62 });
  const root = new THREE.Group(),
    body = new THREE.Group(),
    torso = new THREE.Group(),
    head = new THREE.Group();
  root.add(body);
  body.add(torso);
  const meshes: THREE.Mesh[] = [];
  const mesh = (geo: THREE.BufferGeometry, parent: THREE.Object3D, cast = true) => {
    const m = new THREE.Mesh(geo, mat);
    m.castShadow = cast;
    parent.add(m);
    meshes.push(m);
    return m;
  };
  mesh(parts.torso, torso);
  // chibi proportions: a big head reads at a glance from the room camera
  head.position.y = 0.96;
  head.scale.setScalar(1.4);
  torso.add(head);
  mesh(parts.head, head);
  const eyes = mesh(cache.eyes, head, false);
  const arm = (side: number) => {
    const a = new THREE.Group();
    a.position.set(side * 0.28, 0.56, 0);
    torso.add(a);
    mesh(parts.arm, a);
    return a;
  };
  const leg = (side: number) => {
    const t = new THREE.Group();
    t.position.set(side * 0.11, 0.06, 0);
    body.add(t);
    mesh(parts.thigh, t);
    const k = new THREE.Group();
    k.position.y = -0.3;
    t.add(k);
    mesh(parts.shin, k);
    return { t, k };
  };
  const armL = arm(-1),
    armR = arm(1),
    legL = leg(-1),
    legR = leg(1);
  const blob = new THREE.Mesh(kit.G.plane, kit.M.blob);
  blob.scale.set(0.9, 1, 0.9);
  blob.position.y = 0.006;
  blob.renderOrder = -1;
  root.add(blob);
  const carryMat = new THREE.MeshBasicMaterial({ map: kit.T.carry, transparent: true, depthWrite: false, polygonOffset: true, polygonOffsetFactor: -4 });
  const carryShadow = new THREE.Mesh(kit.G.plane, carryMat);
  carryShadow.visible = false;
  carryShadow.renderOrder = 4;
  root.add(carryShadow);
  if (kind) {
    const p = prop(kit, kind);
    p.scale.setScalar(1.5);
    p.position.set(0, -0.42, 0.06);
    p.rotation.x = -0.4;
    armL.add(p);
  }
  // big enough that faces and hats read when the whole office is in view
  const scale = kind ? 1.45 : 1.75;
  root.scale.setScalar(scale);
  const [tag, tagObj] = label(kind ? 'tag sub' : 'tag');
  const [bubble, bubObj] = label('bubble');
  const [bang, bangObj] = label('bang', '<span>!</span>');
  const [zzz, zzzObj] = label('zzz', '<span>z</span><span>z</span><span>Z</span>');
  for (const o of [tagObj, bubObj, bangObj]) {
    o.position.set(0, 0.4, 0);
    head.add(o);
  }
  zzzObj.position.set(0, 0.4, 0);
  head.add(zzzObj);
  return {
    root, body, torso, head, armL, armR, legL, legR, eyes, meshes, mat, carryShadow, carryMat, scale,
    labels: { tag, bubble, bang, zzz, objects: [tagObj, bubObj, bangObj] },
    outline: null,
  };
}

const outlineShader = (color: string) =>
  new THREE.ShaderMaterial({
    uniforms: { color: { value: new THREE.Color(color) }, w: { value: 0.03 } },
    side: THREE.BackSide,
    vertexShader: 'uniform float w; void main() { vec3 p = position + normalize(normal) * w; gl_Position = projectionMatrix * modelViewMatrix * vec4(p, 1.0); }',
    fragmentShader: 'uniform vec3 color; void main() { gl_FragColor = vec4(color, 1.0); }',
  });

/** The hovered (white) and selected (blue) outline: the same meshes again, pushed out, back faces only. */
export const OUTLINES = { hover: outlineShader('#FFFFFF'), selected: outlineShader('#3D9BFF') };

export function setOutline(rig: Rig, mode: '' | 'hover' | 'selected') {
  if (!mode && !rig.outline) return;
  if (!rig.outline) {
    rig.outline = rig.meshes
      .filter((m) => m !== rig.eyes)
      .map((m) => {
        const o = new THREE.Mesh(m.geometry, OUTLINES.hover);
        o.renderOrder = -0.5;
        m.add(o);
        return o;
      });
  }
  for (const o of rig.outline) {
    o.visible = !!mode;
    if (mode) o.material = OUTLINES[mode];
  }
}

/** Frees the rig's own material and labels; geometry stays in the cache. */
export function disposeRig(rig: Rig) {
  rig.mat.dispose();
  rig.carryMat.dispose();
  rig.root.traverse((o) => {
    if (o instanceof CSS2DObject) o.element.remove();
  });
}
