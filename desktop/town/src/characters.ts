// Chibi characters from primitives: a vertex-coloured head (with hair, blush and smile), torso, arms, legs and
// a helper's prop, merged into one skinned mesh on a small skeleton, so a character is one draw. Everyone with
// the same look shares the geometry. Each character has its own material so it can fade, and DOM labels (name
// tag, speech bubble, "!", Zzz) pinned over its head.
import * as THREE from 'three';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';
import { CSS2DObject } from 'three/addons/renderers/CSS2DRenderer.js';
import type { Kit } from './materials';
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

/** The skeleton every character shares: bone index, parent, rest position and scale. */
const BONES = {
  body: { i: 0, parent: -1, at: [0, 0, 0], scale: 1 },
  torso: { i: 1, parent: 0, at: [0, 0, 0], scale: 1 },
  head: { i: 2, parent: 1, at: [0, 0.96, 0], scale: 1.4 },
  eyes: { i: 3, parent: 2, at: [0, 0, 0], scale: 1 },
  armL: { i: 4, parent: 1, at: [-0.28, 0.56, 0], scale: 1 },
  armR: { i: 5, parent: 1, at: [0.28, 0.56, 0], scale: 1 },
  thighL: { i: 6, parent: 0, at: [-0.11, 0.06, 0], scale: 1 },
  thighR: { i: 7, parent: 0, at: [0.11, 0.06, 0], scale: 1 },
  shinL: { i: 8, parent: 6, at: [0, -0.3, 0], scale: 1 },
  shinR: { i: 9, parent: 7, at: [0, -0.3, 0], scale: 1 },
} as const;
type BoneName = keyof typeof BONES;
const BONE_LIST = Object.keys(BONES) as BoneName[];

function skeleton(): Record<BoneName, THREE.Bone> {
  const out = {} as Record<BoneName, THREE.Bone>;
  for (const n of BONE_LIST) {
    const def = BONES[n],
      b = new THREE.Bone();
    b.position.set(def.at[0], def.at[1], def.at[2]);
    b.scale.setScalar(def.scale);
    out[n] = b;
    if (def.parent >= 0) out[BONE_LIST[def.parent]].add(b);
  }
  return out;
}

/** Each bone's rest matrix in the character's own space, where its part's vertices are laid out. */
const REST = (() => {
  const bones = skeleton();
  bones.body.updateMatrixWorld(true);
  return Object.fromEntries(BONE_LIST.map((n) => [n, bones[n].matrixWorld.clone()])) as Record<BoneName, THREE.Matrix4>;
})();

/** A part laid out on its bone: moved to the rest pose and weighted fully to that one bone. */
function onBone(geo: THREE.BufferGeometry, bone: BoneName): THREE.BufferGeometry {
  const g = geo.applyMatrix4(REST[bone]);
  const n = g.attributes.position.count,
    idx = new Uint16Array(n * 4),
    w = new Float32Array(n * 4);
  for (let i = 0; i < n; i++) {
    idx[i * 4] = BONES[bone].i;
    w[i * 4] = 1;
  }
  g.setAttribute('skinIndex', new THREE.Uint16BufferAttribute(idx, 4));
  g.setAttribute('skinWeight', new THREE.Float32BufferAttribute(w, 4));
  return g;
}

/** One character's whole body as one skinned geometry, shared by everyone with the same look and kind, and
 *  freed when the last of them leaves. */
export class RigCache {
  private shapes = new Map<string, { geo: THREE.BufferGeometry; users: number }>();

  of(look: Look, kind?: string): THREE.BufferGeometry {
    const key = keyOf(look, kind);
    const hit = this.shapes.get(key);
    if (hit) {
      hit.users++;
      return hit.geo;
    }
    const geo = build(look, kind);
    this.shapes.set(key, { geo, users: 1 });
    return geo;
  }

  release(look: Look, kind?: string) {
    const key = keyOf(look, kind),
      hit = this.shapes.get(key);
    if (!hit || --hit.users > 0) return;
    hit.geo.dispose();
    this.shapes.delete(key);
  }

  get size() {
    return this.shapes.size;
  }

  dispose() {
    for (const s of this.shapes.values()) s.geo.dispose();
    this.shapes.clear();
  }
}

const keyOf = (look: Look, kind?: string) => `${kind ?? ''}|${JSON.stringify(look)}`;

function build(look: Look, kind?: string): THREE.BufferGeometry {
  const blush = (x: number) => tint(new THREE.SphereGeometry(0.045, 8, 6).scale(1, 0.55, 0.4).translate(x, -0.075, 0.18), '#F29A9A');
  const parts: THREE.BufferGeometry[] = [];
  const add = (bone: BoneName, list: THREE.BufferGeometry[]) => parts.push(onBone(merge(list), bone));
  add('head', [
    tint(new THREE.SphereGeometry(0.235, 22, 16), look.skin),
    ...hairParts(look),
    blush(-0.15),
    blush(0.15),
    tint(new THREE.TorusGeometry(0.05, 0.012, 5, 10, Math.PI).rotateZ(Math.PI).translate(0, -0.08, 0.214), '#6B3B32'),
  ]);
  add(
    'eyes',
    [-0.085, 0.085].flatMap((x) => [
      tint(new THREE.SphereGeometry(0.04, 10, 8).scale(0.85, 1.15, 0.5).translate(x, 0, 0.212), '#1B1B20'),
      tint(new THREE.SphereGeometry(0.012, 6, 4).translate(x + 0.012, 0.018, 0.232), '#FFFFFF'),
    ]),
  );
  const torso = [
    tint(new THREE.CapsuleGeometry(0.22, 0.24, 6, 16).translate(0, 0.36, 0), look.shirt),
    tint(new THREE.CylinderGeometry(0.226, 0.226, 0.07, 16).translate(0, 0.17, 0), '#2E3440'),
  ];
  if (look.accessory === 'scarf')
    torso.push(
      tint(new THREE.TorusGeometry(0.17, 0.065, 8, 20).rotateX(Math.PI / 2).translate(0, 0.66, 0.01), look.accent),
      tint(new THREE.BoxGeometry(0.1, 0.24, 0.05).rotateZ(0.15).translate(0.08, 0.5, 0.2), look.accent),
    );
  add('torso', torso);
  const arm = () => [tint(new THREE.CapsuleGeometry(0.068, 0.22, 4, 10).translate(0, -0.17, 0), look.shirt), tint(new THREE.SphereGeometry(0.075, 10, 8).translate(0, -0.37, 0), look.skin)];
  add('armL', [...arm(), ...(kind ? prop(kind) : [])]);
  add('armR', arm());
  const thigh = () => [tint(new THREE.CapsuleGeometry(0.09, 0.16, 4, 10).translate(0, -0.15, 0), '#3B4257')];
  const shin = () => [
    tint(new THREE.CapsuleGeometry(0.085, 0.14, 4, 10).translate(0, -0.13, 0), '#3B4257'),
    tint(new THREE.SphereGeometry(0.1, 10, 8).scale(0.9, 0.55, 1.35).translate(0, -0.29, 0.04), '#2A2A30'),
  ];
  add('thighL', thigh());
  add('thighR', thigh());
  add('shinL', shin());
  add('shinR', shin());
  const geo = merge(parts);
  for (const g of parts) g.dispose();
  return geo;
}

/** The kind's prop, held in the left hand: a hammer, a magnifier, a tablet or a book. */
function prop(kind: string): THREE.BufferGeometry[] {
  const box = (x: number, y: number, z: number, sx: number, sy: number, sz: number, hex: string) => tint(new THREE.BoxGeometry(sx, sy, sz).translate(x, y, z), hex);
  const rod = (y: number, r: number, len: number, hex: string) => tint(new THREE.CylinderGeometry(r, r, len, 10).translate(0, y, 0), hex);
  let p: THREE.BufferGeometry[];
  if (kind === 'builder') p = [rod(-0.08, 0.0175, 0.32, '#8A5A3A'), box(0, 0.08, 0, 0.17, 0.07, 0.07, '#B9BEC6')];
  else if (kind === 'reviewer')
    p = [
      tint(new THREE.TorusGeometry(0.075, 0.016, 8, 20).translate(0, 0.1, 0), '#D9A441'),
      tint(new THREE.CircleGeometry(0.07, 20).translate(0, 0.1, 0), '#CFE9FF'),
      rod(-0.04, 0.015, 0.15, '#8A5A3A'),
    ];
  else if (kind === 'designer') p = [box(0, 0.05, 0, 0.2, 0.27, 0.018, '#2A2D33'), box(0, 0.05, 0.011, 0.17, 0.23, 0.002, '#9FD8F0')];
  else p = [box(0, 0.04, 0, 0.17, 0.23, 0.05, '#4A80DD'), box(0.012, 0.04, 0, 0.15, 0.21, 0.045, '#FFFFFF')];
  // held in the hand: the old prop group's place in the arm
  const m = new THREE.Matrix4().compose(new THREE.Vector3(0, -0.42, 0.06), new THREE.Quaternion().setFromEuler(new THREE.Euler(-0.4, 0, 0)), new THREE.Vector3(1.5, 1.5, 1.5));
  return p.map((g) => g.applyMatrix4(m));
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
  body: THREE.Bone;
  torso: THREE.Bone;
  head: THREE.Bone;
  armL: THREE.Bone;
  armR: THREE.Bone;
  legL: { t: THREE.Bone; k: THREE.Bone };
  legR: { t: THREE.Bone; k: THREE.Bone };
  eyes: THREE.Bone;
  mesh: THREE.SkinnedMesh;
  meshes: THREE.Mesh[];
  mat: THREE.MeshStandardMaterial;
  carryShadow: THREE.Mesh;
  carryMat: THREE.MeshBasicMaterial;
  scale: number;
  look: Look;
  kind?: string;
  labels: Labels;
  outline: THREE.SkinnedMesh | null;
}

function label(cls: string, html = ''): [HTMLDivElement, CSS2DObject] {
  const el = document.createElement('div');
  el.className = cls;
  el.innerHTML = html;
  return [el, new CSS2DObject(el)];
}

/** A character rig for `look`: one skinned mesh (one draw) whose bones the poses move. Helpers (`kind` set) are
 *  smaller and carry their kind's prop. */
export function makeRig(kit: Kit, cache: RigCache, look: Look, kind?: string): Rig {
  const mat = new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.62 });
  const root = new THREE.Group();
  const bones = skeleton();
  const mesh = new THREE.SkinnedMesh(cache.of(look, kind), mat);
  mesh.castShadow = true;
  mesh.add(bones.body);
  root.add(mesh);
  root.updateMatrixWorld(true);
  mesh.bind(new THREE.Skeleton(BONE_LIST.map((n) => bones[n])));
  const carryMat = new THREE.MeshBasicMaterial({ map: kit.T.carry, transparent: true, depthWrite: false, polygonOffset: true, polygonOffsetFactor: -4 });
  const carryShadow = new THREE.Mesh(kit.G.plane, carryMat);
  carryShadow.visible = false;
  carryShadow.renderOrder = 4;
  root.add(carryShadow);
  // big enough that faces and hats read when the whole office is in view
  const scale = kind ? 1.45 : 1.75;
  root.scale.setScalar(scale);
  const [tag, tagObj] = label(kind ? 'tag sub' : 'tag');
  const [bubble, bubObj] = label('bubble');
  const [bang, bangObj] = label('bang', '<span>!</span>');
  const [zzz, zzzObj] = label('zzz', '<span>z</span><span>z</span><span>Z</span>');
  for (const o of [tagObj, bubObj, bangObj, zzzObj]) {
    o.position.set(0, 0.4, 0);
    bones.head.add(o);
  }
  return {
    root, body: bones.body, torso: bones.torso, head: bones.head, armL: bones.armL, armR: bones.armR,
    legL: { t: bones.thighL, k: bones.shinL }, legR: { t: bones.thighR, k: bones.shinR }, eyes: bones.eyes,
    mesh, meshes: [mesh], mat, carryShadow, carryMat, scale, look, kind,
    labels: { tag, bubble, bang, zzz, objects: [tagObj, bubObj, bangObj] },
    outline: null,
  };
}

const outlineShader = (color: string) =>
  new THREE.ShaderMaterial({
    uniforms: { color: { value: new THREE.Color(color) }, w: { value: 0.03 } },
    side: THREE.BackSide,
    vertexShader: `#include <common>
#include <skinning_pars_vertex>
uniform float w;
void main() {
  #include <skinbase_vertex>
  #include <begin_vertex>
  #include <beginnormal_vertex>
  #include <skinnormal_vertex>
  #include <skinning_vertex>
  gl_Position = projectionMatrix * modelViewMatrix * vec4(transformed + normalize(objectNormal) * w, 1.0);
}`,
    fragmentShader: 'uniform vec3 color; void main() { gl_FragColor = vec4(color, 1.0); }',
  });

/** The hovered (white) and selected (blue) outline: the body again on the same bones, pushed out, back faces only. */
export const OUTLINES = { hover: outlineShader('#FFFFFF'), selected: outlineShader('#3D9BFF') };

export function setOutline(rig: Rig, mode: '' | 'hover' | 'selected') {
  if (!mode && !rig.outline) return;
  if (!rig.outline) {
    const o = new THREE.SkinnedMesh(rig.mesh.geometry, OUTLINES.hover);
    o.bind(rig.mesh.skeleton, rig.mesh.bindMatrix);
    o.renderOrder = -0.5;
    rig.root.add(o);
    rig.outline = o;
  }
  rig.outline.visible = !!mode;
  if (mode) rig.outline.material = OUTLINES[mode];
}

/** Frees the rig's own materials and labels; its geometry is the cache's, released by the caller. */
export function disposeRig(rig: Rig) {
  rig.mesh.skeleton.dispose();
  rig.mat.dispose();
  rig.carryMat.dispose();
  rig.root.traverse((o) => {
    if (o instanceof CSS2DObject) o.element.remove();
  });
}
