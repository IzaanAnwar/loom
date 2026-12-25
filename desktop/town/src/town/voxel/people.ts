// Residents built from boxes: a big head with a painted face, a short smock, mitten hands, stubby legs, a role's
// hat and tool. Every resident shares two instanced meshes (heads, and every other box), so the whole town costs
// two draws. A resident's boxes ride an invisible skeleton posed by the shared motion rules; up close (the street
// tier) it moves, from the district it holds its pose.
import * as THREE from 'three';
import { eyeOpen, poseTargets, walkSpeed, type Pose as RigPose } from '../../motion';
import { RIG_POSE, WALK_MAX, walkTop } from '../poses';
import type { ResidentNode } from '../spec';
import { Blocks, type VoxelMaterials } from './blocks';
import { mix } from './world';

const SKIN = ['#F4D4B8', '#E6B48C', '#C98D62', '#94603F', '#F8DFCB'];
const HAIR = ['#2E2420', '#4D3426', '#20212A', '#7E5435', '#C49058', '#5A5A63'];
const STYLES = ['crop', 'bun', 'bob', 'beanie', 'spiky', 'tail'] as const;
// trousers in warm earth tones, never blue denim
const PANTS = ['#5A4636', '#4B4A44', '#6B5845', '#46503F', '#5E4A58', '#3F3A36'];
const ACCENTS = ['#F2C14E', '#E15D6A', '#2FA7A0', '#4A80DD', '#8C67D6', '#F29A6B'];
const SHIRTS = ['#E15D6A', '#4A80DD', '#2FA7A0', '#F2C14E', '#8C67D6', '#F29A6B'];
const ROLE_HAT: Record<string, string> = { builder: 'hardhat', designer: 'beret', qa: 'visor' };
/** Box slots per resident: the most any look below needs (a spiky-haired reviewer, 46), rounded up. */
export const PARTS = 48;

type Bone = 'torso' | 'head' | 'eyes' | 'armL' | 'armR' | 'thighL' | 'thighR' | 'shinL' | 'shinR';
type Part = [Bone, number, number, number, number, number, number, string];

export const hashOf = (s: string) => [...s].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7);

interface Look {
  style: (typeof STYLES)[number];
  acc: 'none' | 'glasses' | 'headphones' | 'scarf';
  hat: string | null;
  accent: string;
}

function lookOf(key: string, role?: string): Look {
  const h = hashOf(key);
  const look: Look = { style: STYLES[(h >> 7) % 6], acc: (['none', 'glasses', 'headphones', 'scarf'] as const)[(h >> 11) % 4], hat: null, accent: ACCENTS[(h >> 5) % ACCENTS.length] };
  if (role) {
    look.acc = role === 'reviewer' ? 'glasses' : role === 'research' || role === 'researcher' ? 'headphones' : 'none';
    look.hat = ROLE_HAT[role] ?? null;
  }
  return look;
}

interface Colours {
  shirt: string;
  skin: string;
  hair: string;
  pants: string;
  under: string;
  hem: string;
  accent: string;
  role?: string;
}

/** The boxes of one resident, on their bones: [bone, x0, y0, z0, x1, y1, z1, colour]. */
export function partsOf(look: Look, c: Colours): Part[] {
  const P: Part[] = [];
  const b = (bone: Bone, x0: number, y0: number, z0: number, x1: number, y1: number, z1: number, col: string) => P.push([bone, x0, y0, z0, x1, y1, z1, col]);
  // a cream undershirt under a smock, flared at the hem, with a pocket
  b('torso', -0.2, 0.14, -0.135, 0.2, 0.64, 0.135, c.under);
  b('torso', -0.215, 0.12, -0.15, 0.215, 0.56, 0.15, c.shirt);
  b('torso', -0.245, 0.02, -0.17, 0.245, 0.17, 0.17, c.shirt);
  b('torso', -0.245, 0.02, 0.165, 0.245, 0.06, 0.175, c.hem);
  b('torso', 0.04, 0.24, 0.148, 0.15, 0.34, 0.158, c.hem);
  b('torso', -0.16, 0.5, 0.148, 0.16, 0.56, 0.158, c.hem);
  for (const s of ['armL', 'armR'] as const) {
    b(s, -0.075, -0.12, -0.075, 0.075, 0.06, 0.075, c.shirt);
    b(s, -0.065, -0.3, -0.065, 0.065, -0.11, 0.065, c.under);
    b(s, -0.08, -0.43, -0.08, 0.08, -0.29, 0.08, c.skin);
  }
  for (const s of ['thighL', 'thighR'] as const) b(s, -0.09, -0.32, -0.09, 0.09, 0.02, 0.09, c.pants);
  for (const s of ['shinL', 'shinR'] as const) {
    b(s, -0.085, -0.25, -0.085, 0.085, 0.0, 0.085, c.pants);
    b(s, -0.095, -0.33, -0.1, 0.095, -0.24, 0.135, '#2B2B33');
  }
  // eyes: dark blocks with a light pixel; they squash to a line to blink or sleep
  for (const x of [-0.085, 0.085]) {
    b('eyes', x - 0.03, -0.045, 0.2, x + 0.03, 0.035, 0.218, '#1C1C22');
    b('eyes', x, 0.005, 0.218, x + 0.02, 0.025, 0.224, '#FFFFFF');
  }
  const H = c.hair;
  b('head', -0.215, 0.15, -0.215, 0.215, 0.255, 0.215, H);
  b('head', -0.215, -0.13, -0.225, 0.215, 0.15, -0.16, H);
  b('head', -0.225, 0.0, -0.215, -0.17, 0.15, 0.1, H);
  b('head', 0.17, 0.0, -0.215, 0.225, 0.15, 0.1, H);
  if (!look.hat) {
    b('head', -0.215, 0.09, 0.16, 0.0, 0.16, 0.222, H);
    b('head', 0.0, 0.11, 0.16, 0.215, 0.16, 0.222, H);
  }
  const st = look.hat ? 'crop' : look.style;
  if (st === 'bun') b('head', -0.08, 0.255, -0.17, 0.08, 0.39, -0.02, H);
  if (st === 'bob') {
    b('head', -0.235, -0.16, -0.215, -0.17, 0.15, 0.14, H);
    b('head', 0.17, -0.16, -0.215, 0.235, 0.15, 0.14, H);
    b('head', -0.215, -0.2, -0.235, 0.215, 0.15, -0.17, H);
  }
  if (st === 'spiky') for (const [x, z, h] of [[-0.12, -0.05, 0.36], [0.02, 0.06, 0.34], [0.12, -0.1, 0.37], [-0.02, -0.16, 0.33]]) b('head', x - 0.06, 0.25, z - 0.06, x + 0.06, h, z + 0.06, H);
  if (st === 'tail') {
    b('head', -0.06, -0.16, -0.31, 0.06, 0.12, -0.215, H);
    b('head', -0.07, 0.06, -0.27, 0.07, 0.14, -0.21, c.accent);
  }
  if (st === 'beanie') {
    b('head', -0.225, 0.13, -0.225, 0.225, 0.31, 0.225, c.accent);
    b('head', -0.235, 0.07, -0.235, 0.235, 0.15, 0.235, c.accent);
    b('head', -0.05, 0.31, -0.05, 0.05, 0.39, 0.05, '#FFF6E3');
  }
  if (look.hat === 'hardhat') {
    b('head', -0.235, 0.13, -0.235, 0.235, 0.31, 0.235, '#F2C14E');
    b('head', -0.06, 0.31, -0.2, 0.06, 0.35, 0.2, '#E2A934');
    b('head', -0.235, 0.1, 0.2, 0.235, 0.15, 0.33, '#E2A934');
  }
  if (look.hat === 'beret') {
    b('head', -0.2, 0.2, -0.23, 0.27, 0.3, 0.22, '#C8463D');
    b('head', 0.0, 0.3, -0.03, 0.05, 0.35, 0.02, '#C8463D');
  }
  if (look.hat === 'visor') {
    b('head', -0.228, 0.1, -0.228, 0.228, 0.18, 0.228, '#2E9E6A');
    b('head', -0.2, 0.1, 0.22, 0.2, 0.135, 0.34, '#2E9E6A');
  }
  if (look.acc === 'glasses') {
    for (const x of [-0.085, 0.085]) {
      b('head', x - 0.065, 0.045, 0.21, x + 0.065, 0.065, 0.232, '#26262B');
      b('head', x - 0.065, -0.07, 0.21, x + 0.065, -0.05, 0.232, '#26262B');
      b('head', x - 0.065, -0.07, 0.21, x - 0.045, 0.065, 0.232, '#26262B');
      b('head', x + 0.045, -0.07, 0.21, x + 0.065, 0.065, 0.232, '#26262B');
    }
    b('head', -0.02, 0.02, 0.21, 0.02, 0.04, 0.232, '#26262B');
  }
  if (look.acc === 'headphones') {
    b('head', -0.24, 0.2, -0.03, 0.24, 0.26, 0.03, '#2E3440');
    for (const s of [-1, 1]) {
      b('head', s > 0 ? 0.2 : -0.24, 0.0, -0.03, s > 0 ? 0.24 : -0.2, 0.2, 0.03, '#2E3440');
      b('head', s > 0 ? 0.215 : -0.28, -0.1, -0.08, s > 0 ? 0.28 : -0.215, 0.07, 0.08, c.accent);
    }
  }
  if (look.acc === 'scarf') {
    b('torso', -0.23, 0.55, -0.16, 0.23, 0.66, 0.16, c.accent);
    b('torso', 0.04, 0.32, 0.14, 0.13, 0.56, 0.18, c.accent);
  }
  // the role's tool, in the left hand
  if (c.role === 'builder') {
    b('armL', -0.025, -0.62, 0.05, 0.025, -0.3, 0.1, '#8A5A3A');
    b('armL', -0.1, -0.36, 0.035, 0.1, -0.28, 0.115, '#B9BEC6');
  }
  if (c.role === 'reviewer') {
    for (const [a, bb, cc, d] of [[-0.09, -0.62, 0.09, -0.6], [-0.09, -0.46, 0.09, -0.44], [-0.09, -0.62, -0.07, -0.44], [0.07, -0.62, 0.09, -0.44]]) b('armL', a, bb, 0.08, cc, d, 0.1, '#D9A441');
    b('armL', -0.07, -0.6, 0.085, 0.07, -0.46, 0.09, '#CFE9FF');
  }
  if (c.role === 'designer') {
    b('armL', -0.11, -0.66, 0.08, 0.11, -0.32, 0.11, '#2A2D33');
    b('armL', -0.09, -0.63, 0.11, 0.09, -0.35, 0.115, '#9FD8F0');
  }
  if (c.role === 'qa') {
    b('armL', -0.1, -0.66, 0.08, 0.1, -0.32, 0.105, '#B9875A');
    b('armL', -0.085, -0.62, 0.105, 0.085, -0.36, 0.11, '#FFFFFF');
  }
  if (c.role === 'research' || c.role === 'researcher') {
    b('armL', -0.09, -0.62, 0.06, 0.09, -0.36, 0.13, '#4A80DD');
    b('armL', -0.08, -0.61, 0.13, 0.08, -0.37, 0.135, '#FFFFFF');
  }
  return P;
}

interface Rig {
  root: THREE.Group;
  body: THREE.Group;
  torso: THREE.Group;
  head: THREE.Group;
  eyes: THREE.Group;
  armL: THREE.Group;
  armR: THREE.Group;
  thighL: THREE.Group;
  thighR: THREE.Group;
  shinL: THREE.Group;
  shinR: THREE.Group;
}

interface Person {
  slot: number;
  rig: Rig;
  parts: { bone: THREE.Object3D; m: THREE.Matrix4; c: THREE.Vector3; s: THREE.Vector3 }[];
  scale: number;
  phase: number;
  beat: number;
  node: ResidentNode;
  /** The node's fields when last posed, to skip a still resident. */
  posed: string;
  /** Where the body is now: it walks to the node's spot when that moves. */
  x: number;
  z: number;
  yaw: number;
  /** Walking: its speed, its top speed for this walk, and how far it went (the stride's phase). */
  v: number;
  top: number;
  walked: number;
}

/** Further than this, a resident is simply there: across the whole town. */
const WALK_FAR = 260;
/** A move shorter than this is a step in place, not a walk. */
const ARRIVED = 0.05;

function skeleton(): Rig {
  const g = () => new THREE.Group();
  const root = g(),
    body = g(),
    torso = g(),
    head = g(),
    eyes = g();
  root.add(body);
  body.add(torso);
  head.position.y = 0.96;
  head.scale.setScalar(1.4);
  torso.add(head);
  head.add(eyes);
  const arm = (side: number) => {
    const a = g();
    a.position.set(side * 0.28, 0.56, 0);
    torso.add(a);
    return a;
  };
  const leg = (side: number) => {
    const t = g();
    t.position.set(side * 0.11, 0.06, 0);
    body.add(t);
    const k = g();
    k.position.y = -0.3;
    t.add(k);
    return [t, k];
  };
  const [thighL, shinL] = leg(-1),
    [thighR, shinR] = leg(1);
  return { root, body, torso, head, eyes, armL: arm(-1), armR: arm(1), thighL, thighR, shinL, shinR };
}

const ZERO = new THREE.Matrix4().makeScale(0, 0, 0);
const M = new THREE.Matrix4();
const HEAD_C = new THREE.Vector3(0, -0.02, 0),
  HEAD_S = new THREE.Vector3(0.44, 0.44, 0.42);
const HEAD = new THREE.Matrix4().compose(HEAD_C, new THREE.Quaternion(), HEAD_S);
const BLOB = new THREE.PlaneGeometry(1, 1).rotateX(-Math.PI / 2);
const B4 = new THREE.Matrix4(),
  BQ = new THREE.Quaternion(),
  BV = new THREE.Vector3(),
  BS = new THREE.Vector3();

/** The floor under a point, below `feet`; flat ground when the look has no light field yet. */
export type GroundAt = (x: number, z: number, feet: number) => number;

export class VoxelPeople {
  readonly group = new THREE.Group();
  readonly heads: THREE.InstancedMesh;
  readonly cubes: THREE.InstancedMesh;
  /** A soft shadow under each resident, in one draw: residents never enter the shadow map. */
  readonly blobs: THREE.InstancedMesh;
  private people = new Map<string, Person>();
  private free: number[];
  private top = 0;

  constructor(
    M: VoxelMaterials,
    private readonly capacity: number,
    private readonly ground: GroundAt = () => 0.13,
  ) {
    const cube = new Blocks().box(-0.5, -0.5, -0.5, 0.5, 0.5, 0.5, { all: 'shirt' }, '#ffffff', { fit: true, ao: 1 }).geometry();
    const head = new Blocks().box(-0.5, -0.5, -0.5, 0.5, 0.5, 0.5, { pz: 'face', all: 'skin' }, '#ffffff', { fit: true, ao: 1 }).geometry();
    this.heads = new THREE.InstancedMesh(head, M.solidInstanced, capacity);
    this.cubes = new THREE.InstancedMesh(cube, M.solidInstanced, capacity * PARTS);
    for (const im of [this.heads, this.cubes]) {
      im.castShadow = false;
      im.receiveShadow = true;
      im.frustumCulled = false;
      im.count = 0;
      im.raycast = () => {};
      im.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
      this.group.add(im);
    }
    const blobMat = new THREE.ShaderMaterial({
      vertexShader: /* glsl */ `varying vec2 vUv; void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * instanceMatrix * vec4(position, 1.0); }`,
      fragmentShader: /* glsl */ `varying vec2 vUv; void main() { float d = length(vUv - 0.5) * 2.0; float a = smoothstep(1.0, 0.25, d) * 0.34; a = floor(a * 12.0 + 0.5) / 12.0; gl_FragColor = vec4(0.06, 0.07, 0.1, a); }`,
      transparent: true,
      depthWrite: false,
    });
    this.blobs = new THREE.InstancedMesh(BLOB, blobMat, capacity);
    this.blobs.count = 0;
    this.blobs.frustumCulled = false;
    this.blobs.raycast = () => {};
    this.blobs.renderOrder = 1;
    this.blobs.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
    this.group.add(this.blobs);
    // colour buffers exist from the start, so a shader never recompiles when the first resident arrives
    this.heads.setColorAt(0, new THREE.Color('#ffffff'));
    this.cubes.setColorAt(0, new THREE.Color('#ffffff'));
    this.free = Array.from({ length: capacity }, (_, i) => capacity - 1 - i);
  }

  /** Residents in the district and street tiers become block people; the rest are freed. */
  sync(nodes: Iterable<ResidentNode>, reduced: boolean) {
    const want = new Map<string, ResidentNode>();
    for (const n of nodes) if (n.lod >= 1) want.set(n.key, n);
    for (const [k, p] of this.people)
      if (!want.has(k)) {
        this.release(p);
        this.people.delete(k);
      }
    for (const n of want.values()) {
      let p = this.people.get(n.key);
      if (!p) {
        const made = this.make(n);
        if (!made) continue;
        this.people.set(n.key, (p = made));
      }
      p.node = n;
      // a new spot is walked to; under reduced motion, or from far away, it is a jump
      const far = Math.hypot(n.x - p.x, n.z - p.z);
      if (reduced || n.lod < 1 || far > WALK_FAR) Object.assign(p, { x: n.x, z: n.z, yaw: n.yaw, v: 0 });
      else if (far > ARRIVED) p.top = walkTop(far);
      const state = `${n.x},${n.z},${n.yaw},${n.pose},${n.lod}`;
      if (state !== p.posed) {
        p.posed = state;
        this.pose(p, 0, reduced);
      }
    }
    this.commit();
  }

  /** Moves everyone in the street tier: typing, breathing, a raised hand. */
  animate(t: number, reduced: boolean) {
    let any = false;
    for (const p of this.people.values())
      if (p.node.lod === 2) {
        this.pose(p, t, reduced);
        any = true;
      }
    if (any) this.commit();
  }

  /** Whether anyone is walking: the stage draws at the motion rate until all arrive. */
  get walking() {
    for (const p of this.people.values()) if (this.walks(p)) return true;
    return false;
  }

  private walks(p: Person) {
    return Math.hypot(p.node.x - p.x, p.node.z - p.z) > ARRIVED;
  }

  /** Moves every walker `dt` seconds along; true while someone still walks. */
  step(dt: number, reduced: boolean, t: number): boolean {
    let any = false,
      moved = false;
    for (const p of this.people.values()) {
      if (!this.walks(p)) continue;
      const dx = p.node.x - p.x,
        dz = p.node.z - p.z,
        remain = Math.hypot(dx, dz);
      p.v = walkSpeed(p.v, dt, remain, p.top);
      const d = Math.min(remain, p.v * dt);
      p.x += (dx / remain) * d;
      p.z += (dz / remain) * d;
      p.walked += d;
      p.yaw = Math.atan2(dx, dz);
      if (!this.walks(p)) Object.assign(p, { x: p.node.x, z: p.node.z, yaw: p.node.yaw, v: 0 });
      else any = true;
      this.pose(p, t, reduced);
      moved = true;
    }
    if (moved) this.commit();
    return any;
  }

  /** Where each walker's body is now, for its name tag to follow. */
  *walkers(): Iterable<{ id: string; x: number; z: number }> {
    for (const p of this.people.values()) if (p.v > 0 || this.walks(p)) yield { id: p.node.id, x: p.x, z: p.z };
  }

  get fullCount() {
    let n = 0;
    for (const p of this.people.values()) if (p.node.lod === 2) n++;
    return n;
  }

  get count() {
    return this.people.size;
  }

  private make(n: ResidentNode): Person | null {
    const slot = this.free.pop();
    if (slot === undefined) return null;
    const h = hashOf(n.id);
    const helper = n.kind === 'helper';
    const base = mix(n.hue, SHIRTS[n.seed % SHIRTS.length], 0.45);
    const shirt = helper ? mix(base, '#ffffff', 0.3) : base;
    const look = lookOf(n.id, helper ? n.role ?? 'builder' : undefined);
    const c: Colours = { shirt, skin: SKIN[h % SKIN.length], hair: HAIR[(h >> 3) % HAIR.length], pants: PANTS[(h >> 9) % PANTS.length], under: '#F3EBDD', hem: mix(shirt, '#1E1A16', 0.28), accent: look.accent, role: helper ? n.role ?? 'builder' : undefined };
    const rig = skeleton();
    const scale = helper ? 1.12 : 1.38;
    rig.root.scale.setScalar(scale);
    // head parts were drawn for a smaller head: they scale with it
    const fit = (bone: Bone, v: number, ax: number) => (bone === 'head' || bone === 'eyes' ? (ax === 1 ? (v + 0.02) * 1.1 - 0.02 : v * (ax === 0 ? 1.1 : 1.05)) : v);
    const color = new THREE.Color();
    const parts = partsOf(look, c).slice(0, PARTS).map(([bone, ...q], k) => {
      const [x0, y0, z0, x1, y1, z1] = q.slice(0, 6).map((v, i) => fit(bone, v as number, i % 3));
      this.cubes.setColorAt(slot * PARTS + k, color.set(q[6] as string));
      const c = new THREE.Vector3((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2),
        s = new THREE.Vector3(x1 - x0, y1 - y0, z1 - z0);
      return { bone: rig[bone], m: new THREE.Matrix4().compose(c, new THREE.Quaternion(), s), c, s };
    });
    for (let k = parts.length; k < PARTS; k++) this.cubes.setMatrixAt(slot * PARTS + k, ZERO);
    this.heads.setColorAt(slot, color.set(c.skin));
    this.cubes.instanceColor!.needsUpdate = this.heads.instanceColor!.needsUpdate = true;
    this.top = Math.max(this.top, slot + 1);
    return { slot, rig, parts, scale, phase: (h % 100) / 16, beat: 1 + (h % 37) / 9, node: n, posed: '', x: n.x, z: n.z, yaw: n.yaw, v: 0, top: WALK_MAX, walked: 0 };
  }

  private pose(p: Person, t: number, reduced: boolean) {
    const r = p.rig,
      n = p.node,
      walking = this.walks(p),
      pose: RigPose = walking ? 'walk' : RIG_POSE[n.pose];
    const T = poseTargets(pose, t + p.phase, p.scale, reduced, p.walked);
    r.body.position.y = T.body;
    r.torso.rotation.x = T.torsoX;
    r.head.rotation.set(T.headX, 0, T.headZ);
    r.armL.rotation.set(T.aLx, 0, T.aLz);
    r.armR.rotation.set(T.aRx, 0, T.aRz);
    r.thighL.rotation.x = T.lLt;
    r.thighR.rotation.x = T.lRt;
    r.shinL.rotation.x = T.lLk;
    r.shinR.rotation.x = T.lRk;
    r.eyes.scale.y = n.lod === 2 ? eyeOpen(pose, t, p.beat, reduced) : pose === 'sleep' ? 0.12 : 1;
    r.root.position.set(p.x, 0, p.z);
    r.root.rotation.y = walking ? p.yaw : n.yaw;
    r.root.updateMatrixWorld(true);
    p.parts.forEach((q, k) => this.cubes.setMatrixAt(p.slot * PARTS + k, M.multiplyMatrices(q.bone.matrixWorld, q.m)));
    this.heads.setMatrixAt(p.slot, M.multiplyMatrices(r.head.matrixWorld, HEAD));
    const b = 0.95 * p.scale;
    this.blobs.setMatrixAt(p.slot, B4.compose(BV.set(p.x, this.ground(p.x, p.z, 0.35) + 0.02, p.z), BQ, BS.set(b, 1, b)));
  }

  /** Visits every box of resident `id` (the head too), as the outline draws them. */
  boxes(id: string, visit: (bone: THREE.Matrix4, c: THREE.Vector3, s: THREE.Vector3) => void): boolean {
    const p = this.byId(id);
    if (!p) return false;
    for (const q of p.parts) visit(q.bone.matrixWorld, q.c, q.s);
    visit(p.rig.head.matrixWorld, HEAD_C, HEAD_S);
    return true;
  }

  /** Where resident `id` stands and its drawn scale. */
  feet(id: string) {
    const p = this.byId(id);
    return p ? { x: p.x, y: 0, z: p.z, scale: p.scale } : null;
  }

  private byId(id: string): Person | null {
    for (const p of this.people.values()) if (p.node.id === id) return p;
    return null;
  }

  private release(p: Person) {
    for (let k = 0; k < PARTS; k++) this.cubes.setMatrixAt(p.slot * PARTS + k, ZERO);
    this.heads.setMatrixAt(p.slot, ZERO);
    this.blobs.setMatrixAt(p.slot, ZERO);
    this.free.push(p.slot);
  }

  /** Draws only up to the highest slot in use. */
  private commit() {
    let top = 0;
    for (const p of this.people.values()) top = Math.max(top, p.slot + 1);
    this.top = Math.min(this.capacity, top);
    this.heads.count = this.blobs.count = this.top;
    this.cubes.count = this.top * PARTS;
    this.heads.instanceMatrix.needsUpdate = this.cubes.instanceMatrix.needsUpdate = this.blobs.instanceMatrix.needsUpdate = true;
  }

  dispose() {
    for (const im of [this.heads, this.cubes]) {
      im.geometry.dispose();
      im.dispose();
    }
    this.blobs.dispose();
    (this.blobs.material as THREE.Material).dispose();
  }
}
