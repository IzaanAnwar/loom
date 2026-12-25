// Hover and selection, each a draw or two:
//  - a resident under the pointer gets a white outline and a soft halo behind it; a picked resident keeps an accent
//    outline and a stepped ring at its feet. The outline is one silhouette: the resident's own boxes first mark the
//    stencil, then every box again, inflated, draws only where nothing of the body is, so no line runs between parts;
//  - a home under the pointer lights up a little (the solid program with its own uniform) and corner brackets frame it.
import * as THREE from 'three';
import { Blocks, type VoxelMaterials } from './blocks';

const HOVER = new THREE.Color('#FFFFFF'),
  PICK = new THREE.Color('#3D9BFF');
/** How far the outline stands proud of the body, in metres. */
export const OUTLINE_M = 0.035;

/** One box of a resident: its bone's world matrix, its centre and size in the bone's frame. */
export type BoxVisit = (bone: THREE.Matrix4, c: THREE.Vector3, s: THREE.Vector3) => void;

/** What the selection reads from the people it outlines. */
export interface Outlined {
  /** Visits every box of resident `id`; false when the resident is not drawn as a person. */
  boxes(id: string, visit: BoxVisit): boolean;
  /** Where resident `id` stands and how big it is drawn, or null. */
  feet(id: string): { x: number; y: number; z: number; scale: number } | null;
}

/** What the selection reads from the homes it lights up. */
export interface Lit {
  /** The meshes of resident `id`'s home and their world bounds, or null. */
  home(id: string): { meshes: THREE.Mesh[]; box: THREE.Box3 } | null;
}

const CAP = 2 * 64;

export class Selection {
  readonly group = new THREE.Group();
  private readonly unit = new THREE.BoxGeometry(1, 1, 1);
  private readonly mask: THREE.InstancedMesh;
  private readonly hull: THREE.InstancedMesh;
  private readonly halo: THREE.Mesh;
  private readonly haloMat: THREE.ShaderMaterial;
  private readonly ring: THREE.Mesh;
  private readonly brackets: THREE.Mesh;
  private readonly hi: THREE.MeshLambertMaterial;
  hovered: string | null = null;
  picked: string | null = null;
  private lit: THREE.Mesh[] = [];

  constructor(private readonly M: VoxelMaterials) {
    // the body's own boxes, invisible, write 1 into the stencil where the body is in front
    const maskMat = new THREE.MeshBasicMaterial({ colorWrite: false, depthWrite: false, depthFunc: THREE.LessEqualDepth, polygonOffset: true, polygonOffsetFactor: -1, polygonOffsetUnits: -1 });
    Object.assign(maskMat, { stencilWrite: true, stencilRef: 1, stencilFunc: THREE.AlwaysStencilFunc, stencilZPass: THREE.ReplaceStencilOp });
    this.mask = new THREE.InstancedMesh(this.unit, maskMat, CAP);
    this.mask.renderOrder = 10;
    // the inflated boxes, back faces only, drawn where the stencil is not 1
    const hullMat = new THREE.MeshBasicMaterial({ side: THREE.BackSide, toneMapped: false });
    Object.assign(hullMat, { stencilWrite: true, stencilRef: 1, stencilFunc: THREE.NotEqualStencilFunc, stencilFail: THREE.KeepStencilOp, stencilZFail: THREE.KeepStencilOp, stencilZPass: THREE.KeepStencilOp });
    this.hull = new THREE.InstancedMesh(this.unit, hullMat, CAP);
    this.hull.renderOrder = 11;
    this.hull.setColorAt(0, HOVER);
    for (const im of [this.mask, this.hull]) {
      im.count = 0;
      im.frustumCulled = false;
      im.raycast = () => {};
      im.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
    }
    this.haloMat = new THREE.ShaderMaterial({
      uniforms: { uCol: { value: new THREE.Color('#FFF3D6') }, uA: { value: 0.55 } },
      vertexShader: /* glsl */ `varying vec2 vUv; void main() { vUv = uv; vec4 mv = modelViewMatrix * vec4(0.0, 0.0, 0.0, 1.0); mv.xy += position.xy; gl_Position = projectionMatrix * mv; }`,
      fragmentShader: /* glsl */ `uniform vec3 uCol; uniform float uA; varying vec2 vUv; void main() { float d = length(vUv - 0.5) * 2.0; float f = pow(max(1.0 - d, 0.0), 2.0); gl_FragColor = vec4(uCol * f * uA, 1.0); }`,
      transparent: true,
      depthWrite: false,
      blending: THREE.AdditiveBlending,
    });
    this.halo = new THREE.Mesh(new THREE.PlaneGeometry(2.6, 3.2), this.haloMat);
    this.halo.renderOrder = 6;
    // a ring of 12.5 cm cells at the feet of the picked resident
    const B = new Blocks(),
      q = 0.125;
    for (let x = -1.0; x < 1.0; x += q)
      for (let z = -1.0; z < 1.0; z += q) {
        const r = Math.hypot(x + q / 2, z + q / 2);
        if (r > 0.72 && r < 0.92) B.box(x, 0, z, x + q, 0.02, z + q, 'white', '#ffffff', { faces: ['py'] });
      }
    this.ring = new THREE.Mesh(B.geometry(), new THREE.MeshBasicMaterial({ color: PICK, transparent: true, opacity: 0.9, depthWrite: false, toneMapped: false }));
    this.ring.renderOrder = 2;
    this.brackets = new THREE.Mesh(new THREE.BufferGeometry(), new THREE.MeshBasicMaterial({ color: '#FFFFFF', transparent: true, opacity: 0.95, depthWrite: false, toneMapped: false }));
    this.brackets.renderOrder = 3;
    for (const o of [this.halo, this.ring, this.brackets]) {
      o.visible = false;
      o.raycast = () => {};
      o.frustumCulled = false;
    }
    this.group.add(this.mask, this.hull, this.halo, this.ring, this.brackets);
    this.hi = M.highlight;
  }

  /** The pointer is over resident `id` (or nothing); true when what shows changed. */
  hover(id: string | null, homes: Lit): boolean {
    if (id === this.hovered) return false;
    for (const m of this.lit) m.material = this.M.solid;
    this.lit = [];
    this.hovered = id;
    const h = id ? homes.home(id) : null;
    this.brackets.visible = !!h;
    if (h) {
      for (const m of h.meshes) if (!m.geometry.userData.marked) (m.material = this.hi), this.lit.push(m);
      this.brackets.geometry.dispose();
      this.brackets.geometry = bracketGeo(h.box);
    }
    return true;
  }

  /** Resident `id` is selected (or nothing); true when it changed. */
  pick(id: string | null): boolean {
    if (id === this.picked) return false;
    this.picked = id;
    return true;
  }

  /** Follows the residents' poses; called on every drawn frame. Returns the outlined boxes. */
  step(t: number, people: Outlined): number {
    let k = 0;
    const put = (id: string, color: THREE.Color) => {
      const s = people.feet(id)?.scale ?? 1,
        pad = (2 * OUTLINE_M) / s;
      people.boxes(id, (bone, c, size) => {
        if (k >= CAP) return;
        this.mask.setMatrixAt(k, M4.multiplyMatrices(bone, L4.compose(c, Q, S3.copy(size))));
        this.hull.setMatrixAt(k, M4.multiplyMatrices(bone, L4.compose(c, Q, S3.copy(size).addScalar(pad))));
        this.hull.setColorAt(k, color);
        k++;
      });
    };
    if (this.picked) put(this.picked, PICK);
    if (this.hovered && this.hovered !== this.picked) put(this.hovered, HOVER);
    this.mask.count = this.hull.count = k;
    this.mask.instanceMatrix.needsUpdate = this.hull.instanceMatrix.needsUpdate = true;
    if (this.hull.instanceColor) this.hull.instanceColor.needsUpdate = true;
    const hf = this.hovered ? people.feet(this.hovered) : null;
    this.halo.visible = !!hf;
    if (hf) this.halo.position.set(hf.x, hf.y + 0.95 * hf.scale, hf.z);
    const pf = this.picked ? people.feet(this.picked) : null;
    this.ring.visible = !!pf;
    if (pf) {
      this.ring.position.set(pf.x, Math.max(0.14, pf.y + 0.01), pf.z);
      const r = 1 + Math.sin(t * 3) * 0.04;
      this.ring.scale.set(r, 1, r);
    }
    return k;
  }

  /** True while something shown moves with time (the ring breathes). */
  get moving() {
    return this.ring.visible;
  }

  dispose() {
    this.unit.dispose();
    this.mask.dispose();
    this.hull.dispose();
    for (const m of [this.halo, this.ring, this.brackets]) {
      m.geometry.dispose();
      (m.material as THREE.Material).dispose();
    }
    (this.mask.material as THREE.Material).dispose();
    (this.hull.material as THREE.Material).dispose();
  }
}

const M4 = new THREE.Matrix4(),
  L4 = new THREE.Matrix4(),
  Q = new THREE.Quaternion(),
  S3 = new THREE.Vector3();

/** Corner brackets: three short arms at each of the eight corners, a little outside the box. */
function bracketGeo(box: THREE.Box3): THREE.BufferGeometry {
  const B = new Blocks(),
    o = 0.18;
  let { x: x0, y: y0, z: z0 } = box.min,
    { x: x1, y: y1, z: z1 } = box.max;
  const a = Math.min(0.9, (x1 - x0) / 3, (z1 - z0) / 3),
    w = 0.07;
  x0 -= o;
  z0 -= o;
  x1 += o;
  z1 += o;
  y1 += o;
  y0 = Math.max(0, y0);
  for (const x of [x0, x1])
    for (const y of [y0 + 0.02, y1])
      for (const z of [z0, z1]) {
        const sx = x === x0 ? 1 : -1,
          sy = y === y1 ? -1 : 1,
          sz = z === z0 ? 1 : -1;
        B.box(x, y, z, x + sx * a, y + sy * w, z + sz * w, 'white');
        B.box(x, y, z, x + sx * w, y + sy * a, z + sz * w, 'white');
        B.box(x, y, z, x + sx * w, y + sy * w, z + sz * a, 'white');
      }
  return B.geometry();
}
