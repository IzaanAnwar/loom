// A box mesher that merges any number of boxes into chunk meshes, and the materials that draw them. Each vertex
// carries a tile (its atlas cell), a world-space uv (16 texels a metre), a colour (tint and contact shade) and a
// glow (0 lit by the sun, 1 lit from inside). Vertices are packed: normals, colours, tiles and glow are bytes, so a
// vertex is 29 bytes, not 56. Marked ranges can be rewritten later: windows, lanterns, desk lamps.
import * as THREE from 'three';
import { N, TILE } from './atlas';
import { FIELD_PARS, FINISH_PARS, fieldUniforms, finishUniforms, type VoxelUniforms } from './shader';

export type Face = 'px' | 'nx' | 'py' | 'ny' | 'pz' | 'nz';
/** A tile for every face, or per face with `top`, `side`, `bottom` and `all` as fallbacks; "sign" reads the sign sheet. */
export type Tiles = string | Partial<Record<Face | 'top' | 'side' | 'bottom' | 'all', string>>;

export interface BoxOpts {
  /** The tile spans the face once instead of tiling at 16 texels a metre. */
  fit?: boolean;
  /** A uv rectangle on the sign sheet. */
  rect?: [number, number, number, number];
  glow?: number;
  /** Shade of the bottom of each side face (1 = none). */
  ao?: number;
  skip?: Face[];
  faces?: Face[];
  uvScale?: number;
  colors?: Partial<Record<Face, string>>;
}

/** A switchable range of vertices in one built geometry. */
export interface Mark {
  key: string;
  start: number;
  end: number;
  geo?: THREE.BufferGeometry;
}

type Box = [number, number, number, number, number, number];
type V3 = [number, number, number];
/** The box being built, reused: building allocates nothing per box. */
const BOX: Box = [0, 0, 0, 0, 0, 0];

/** Each face: its normal, its four corners as indices into a box (x0 y0 z0 x1 y1 z1), and its tiling uv as
 *  (corner axis, sign) for u and v. Tables, not functions, so building a box allocates nothing. */
const FACES: Record<Face, { n: V3; c: number[]; u: [number, number]; v: [number, number] }> = {
  px: { n: [1, 0, 0], c: [3, 1, 5, 3, 1, 2, 3, 4, 2, 3, 4, 5], u: [2, -1], v: [1, 1] },
  nx: { n: [-1, 0, 0], c: [0, 1, 2, 0, 1, 5, 0, 4, 5, 0, 4, 2], u: [2, 1], v: [1, 1] },
  py: { n: [0, 1, 0], c: [0, 4, 5, 3, 4, 5, 3, 4, 2, 0, 4, 2], u: [0, 1], v: [2, -1] },
  ny: { n: [0, -1, 0], c: [0, 1, 2, 3, 1, 2, 3, 1, 5, 0, 1, 5], u: [0, 1], v: [2, 1] },
  pz: { n: [0, 0, 1], c: [0, 1, 5, 3, 1, 5, 3, 4, 5, 0, 4, 5], u: [0, 1], v: [1, 1] },
  nz: { n: [0, 0, -1], c: [3, 1, 2, 0, 1, 2, 0, 4, 2, 3, 4, 2], u: [0, -1], v: [1, 1] },
};
const ALL: Face[] = ['px', 'nx', 'py', 'ny', 'pz', 'nz'];
const SIDES = new Set<Face>(['px', 'nx', 'pz', 'nz']);
/** The tile value that sends a face to the sign sheet instead of the atlas. */
export const SIGN_TILE: [number, number] = [255, 255];
const C = new THREE.Color();
const b255 = (v: number) => Math.max(0, Math.min(255, Math.round(v * 255)));

export function tileOf(tiles: Tiles, f: Face): string | undefined {
  if (typeof tiles === 'string') return tiles;
  return tiles[f] ?? (f === 'py' ? tiles.top : f === 'ny' ? tiles.bottom ?? tiles.top : tiles.side) ?? tiles.all;
}

type Typed = Float32Array | Int8Array | Uint8Array | Uint32Array;

/** A growable typed array, so building a chunk never holds a plain number array (8 bytes a value). */
class Grow<T extends Typed> {
  a: T;
  n = 0;
  constructor(private readonly make: (n: number) => T) {
    this.a = make(1024);
  }
  /** Room for `k` more values; the writes after it go straight to `a`. */
  room(k: number) {
    if (this.n + k <= this.a.length) return;
    const b = this.make(Math.max(this.a.length * 2, this.n + k));
    b.set(this.a);
    this.a = b;
  }
  push1(x: number) {
    this.room(1);
    this.a[this.n++] = x;
  }
  push2(x: number, y: number) {
    this.room(2);
    this.a[this.n++] = x;
    this.a[this.n++] = y;
  }
  push3(x: number, y: number, z: number) {
    this.room(3);
    this.a[this.n++] = x;
    this.a[this.n++] = y;
    this.a[this.n++] = z;
  }
  done(): T {
    return this.a.slice(0, this.n) as T;
  }
}

class Bucket {
  p = new Grow((n) => new Float32Array(n));
  n = new Grow((n) => new Int8Array(n));
  c = new Grow((n) => new Uint8Array(n));
  uv = new Grow((n) => new Float32Array(n));
  t = new Grow((n) => new Uint8Array(n));
  g = new Grow((n) => new Uint8Array(n));
  i = new Grow((n) => new Uint32Array(n));
  get count() {
    return this.p.n / 3;
  }
}

export class Blocks {
  private buckets = new Map<string, Bucket>();
  private ox = 0;
  private oy = 0;
  private oz = 0;
  private marks: Mark[] = [];
  private forced: string | null = null;

  /** `chunk`: metres per chunk edge (0: one mesh). */
  constructor(private readonly chunk = 0) {}

  /** Moves the frame later boxes are given in. */
  at(x: number, y: number, z: number) {
    this.ox = x;
    this.oy = y;
    this.oz = z;
    return this;
  }

  private bucket(cx: number, cz: number): Bucket {
    return this.bucketAt(this.keyOf(cx, cz));
  }

  private keyOf(cx: number, cz: number): string {
    return this.forced ?? (this.chunk ? `${Math.floor(cx / this.chunk)},${Math.floor(cz / this.chunk)}` : '0');
  }

  private bucketAt(k: string): Bucket {
    let b = this.buckets.get(k);
    if (!b) this.buckets.set(k, (b = new Bucket()));
    return b;
  }

  /** The box from (x0, y0, z0) to (x1, y1, z1) in the current frame. */
  box(x0: number, y0: number, z0: number, x1: number, y1: number, z1: number, tiles: Tiles, color = '#ffffff', o: BoxOpts = {}) {
    const b = BOX;
    b[0] = Math.min(x0, x1) + this.ox;
    b[1] = Math.min(y0, y1) + this.oy;
    b[2] = Math.min(z0, z1) + this.oz;
    b[3] = Math.max(x0, x1) + this.ox;
    b[4] = Math.max(y0, y1) + this.oy;
    b[5] = Math.max(z0, z1) + this.oz;
    const bk = this.bucket((b[0] + b[3]) / 2, (b[2] + b[5]) / 2);
    C.set(color);
    const r0 = C.r,
      g0 = C.g,
      b0 = C.b;
    const ao = o.ao ?? 0.84,
      glow = b255(o.glow ?? 0),
      sc = o.uvScale ?? 1;
    const asksBottom = typeof tiles === 'object' && !!(tiles.bottom || tiles.ny);
    for (const f of o.faces ?? ALL) {
      if (o.skip?.includes(f)) continue;
      // the camera never looks up: undersides are left out unless a box asks for one (eaves, overhangs)
      if (f === 'ny' && !o.faces && !asksBottom) continue;
      const tn = tileOf(tiles, f);
      if (!tn) continue;
      const tl = tn === 'sign' ? SIGN_TILE : TILE[tn];
      if (!tl) throw new Error(`no tile ${tn}`);
      const F = FACES[f],
        start = bk.count,
        side = SIDES.has(f);
      const fc = o.colors?.[f];
      if (fc) C.set(fc);
      const cr = fc ? C.r : r0,
        cg = fc ? C.g : g0,
        cb = fc ? C.b : b0;
      for (let k = 0; k < 4; k++) {
        const px = b[F.c[k * 3]],
          py = b[F.c[k * 3 + 1]],
          pz = b[F.c[k * 3 + 2]];
        bk.p.push3(px, py, pz);
        bk.n.push3(F.n[0] * 127, F.n[1] * 127, F.n[2] * 127);
        const s = side && k < 2 ? ao : 1;
        bk.c.push3(b255(cr * s), b255(cg * s), b255(cb * s));
        bk.t.push2(tl[0], tl[1]);
        bk.g.push1(glow);
        if (o.rect) bk.uv.push2(k === 0 || k === 3 ? o.rect[0] : o.rect[2], k < 2 ? o.rect[1] : o.rect[3]);
        else if (o.fit) bk.uv.push2(k === 0 || k === 3 ? 0 : 1, k < 2 ? 0 : 1);
        else {
          const u = F.u[0] === 0 ? px : F.u[0] === 1 ? py : pz,
            v = F.v[0] === 0 ? px : F.v[0] === 1 ? py : pz;
          bk.uv.push2(F.u[1] * u * sc, F.v[1] * v * sc);
        }
      }
      bk.i.push3(start, start + 1, start + 2);
      bk.i.push3(start, start + 2, start + 3);
    }
    return this;
  }

  /** The boxes `fn` adds, as a range that can be switched later. */
  mark(fn: () => void): Mark {
    const prev = this.forced;
    this.forced = prev ?? 'm';
    const key = this.keyOf(0, 0),
      b = this.bucketAt(key),
      start = b.count;
    fn();
    this.forced = prev;
    const m: Mark = { key, start, end: b.count };
    this.marks.push(m);
    return m;
  }

  /** Vertices so far, over every chunk. */
  get vertices() {
    let n = 0;
    for (const b of this.buckets.values()) n += b.count;
    return n;
  }

  geometries(): Map<string, THREE.BufferGeometry> {
    const out = new Map<string, THREE.BufferGeometry>();
    for (const [k, b] of this.buckets) {
      if (!b.count) continue;
      const g = new THREE.BufferGeometry();
      g.setAttribute('position', new THREE.BufferAttribute(b.p.done(), 3));
      g.setAttribute('normal', new THREE.BufferAttribute(b.n.done(), 3, true));
      g.setAttribute('color', new THREE.BufferAttribute(b.c.done(), 3, true));
      g.setAttribute('uv', new THREE.BufferAttribute(b.uv.done(), 2));
      g.setAttribute('tile', new THREE.BufferAttribute(b.t.done(), 2));
      g.setAttribute('glow', new THREE.BufferAttribute(b.g.done(), 1, true));
      const idx = b.i.done();
      g.setIndex(new THREE.BufferAttribute(b.count > 65535 ? idx : Uint16Array.from(idx), 1));
      g.computeBoundingSphere();
      g.computeBoundingBox();
      g.userData.marked = k === 'm';
      out.set(k, g);
    }
    for (const m of this.marks) m.geo = out.get(m.key);
    return out;
  }

  /** One mesh per chunk under `parent`. Picking never reads them: the stage picks on the ground. */
  build(parent: THREE.Object3D, mat: THREE.Material, { cast = true, recv = true } = {}): THREE.Mesh[] {
    const meshes: THREE.Mesh[] = [];
    for (const g of this.geometries().values()) {
      const m = new THREE.Mesh(g, mat);
      m.castShadow = cast;
      m.receiveShadow = recv;
      m.raycast = () => {};
      parent.add(m);
      meshes.push(m);
    }
    return meshes;
  }

  /** The single geometry of a mesher with no chunks. */
  geometry(): THREE.BufferGeometry {
    return [...this.geometries().values()][0];
  }
}

/** Once a static chunk is on the GPU its CPU copy is dead weight: drop it, keeping its size for the count. A world
 *  whose context is lost is built again, not uploaded again. */
export function releaseAfterUpload(g: THREE.BufferGeometry) {
  let bytes = g.index ? g.index.array.byteLength : 0;
  for (const a of Object.values(g.attributes)) bytes += (a as THREE.BufferAttribute).array.byteLength;
  g.userData.bytes = bytes;
  const drop = function (this: THREE.BufferAttribute) {
    this.array = new (this.array.constructor as new (n: number) => typeof this.array)(0);
  };
  for (const a of Object.values(g.attributes)) (a as THREE.BufferAttribute).onUpload(drop);
  g.index?.onUpload(drop);
}

/** Rewrites a marked range: its tint, its glow and (optionally) its tile. */
export function setRange(m: Mark, { color, glow, tile }: { color?: string; glow?: number; tile?: string }) {
  if (!m.geo) return;
  const c = m.geo.attributes.color as THREE.BufferAttribute,
    g = m.geo.attributes.glow as THREE.BufferAttribute,
    t = m.geo.attributes.tile as THREE.BufferAttribute;
  const col = color ? C.set(color).clone() : null,
    tl = tile ? TILE[tile] : null;
  for (let i = m.start; i < m.end; i++) {
    if (col) c.setXYZ(i, col.r, col.g, col.b);
    if (glow != null) g.setX(i, glow);
    if (tl) t.setXY(i, tl[0], tl[1]);
  }
  if (col) c.needsUpdate = true;
  if (glow != null) g.needsUpdate = true;
  if (tl) t.needsUpdate = true;
}

export interface VoxelMaterials {
  solid: THREE.MeshLambertMaterial;
  /** The same for instanced meshes: one material drawing both kinds would switch programs at every change. */
  solidInstanced: THREE.MeshLambertMaterial;
  glass: THREE.MeshLambertMaterial;
  water: THREE.MeshLambertMaterial;
  cloud: THREE.MeshLambertMaterial;
  /** Clouds write depth first, so the see-through pass shows only their outer shell. */
  cloudDepth: THREE.MeshBasicMaterial;
  /** The solid material with a warm rim lift: a hovered building. */
  highlight: THREE.MeshLambertMaterial;
  U: VoxelUniforms;
  dispose(): void;
}

/** The block materials over one atlas and one sign sheet, all reading the uniforms `U`. */
export function makeMaterials(atlas: THREE.Texture, signs: THREE.Texture, U: VoxelUniforms): VoxelMaterials {
  const patch = (mat: THREE.MeshLambertMaterial, scroll = false, hi = 0) => {
    const hiU = { value: hi };
    mat.onBeforeCompile = (sh) => {
      Object.assign(sh.uniforms, finishUniforms(U), fieldUniforms(U), { uAtlas: { value: atlas }, uSigns: { value: signs }, uGlowBoost: U.glowBoost, uHi: hiU });
      sh.vertexShader =
        'attribute vec2 tile;\nattribute float glow;\nvarying vec2 vTile;\nvarying vec2 vTUv;\nvarying float vGlow;\nvarying vec3 vWorldP;\nvarying vec3 vNormW;\n' +
        sh.vertexShader.replace('#include <uv_vertex>', '#include <uv_vertex>\n vTile = tile; vTUv = uv; vGlow = glow;').replace(
          '#include <project_vertex>',
          `#include <project_vertex>
  vec4 gW = vec4(transformed, 1.0); vec3 nW = objectNormal;
  #ifdef USE_INSTANCING
  gW = instanceMatrix * gW; nW = mat3(instanceMatrix) * nW;
  #endif
  gW = modelMatrix * gW; vWorldP = gW.xyz; vNormW = normalize(mat3(modelMatrix) * nW);`,
        );
      sh.fragmentShader =
        `uniform sampler2D uAtlas;\nuniform sampler2D uSigns;\nuniform float uGlowBoost;\nuniform float uHi;\nvarying vec2 vTile;\nvarying vec2 vTUv;\nvarying float vGlow;\nvarying vec3 vWorldP;\nvarying vec3 vNormW;\n${FIELD_PARS}\n${FINISH_PARS}\n` +
        sh.fragmentShader
          .replace(
            '#include <map_fragment>',
            `
  vec4 texel;
  if (vTile.x > 254.5) { texel = texture2D(uSigns, vTUv); }
  else {
    vec2 tuv = vTUv${scroll ? ' + vec2(uTime * 0.045, uTime * 0.02)' : ''};
    vec2 tpx = tuv * 16.0;
    // the shader picks the mip itself, so tiling with fract() never seams
    float lod = clamp(0.5 * log2(max(max(dot(dFdx(tpx), dFdx(tpx)), dot(dFdy(tpx), dFdy(tpx))), 1e-6)), 0.0, 3.0);
    texel = textureLod(uAtlas, (vTile + 0.25 + fract(tuv) * 0.5) / ${N.toFixed(1)}, lod);
  }
  if (texel.a < 0.5) discard;
  diffuseColor *= texel;`,
          )
          // sky occlusion and (Low tier) the sun's shadow from the light field; storm shade; the lightning flash
          .replace(
            '#include <aomap_fragment>',
            `
  vec3 nW = normalize(vNormW);
  vec2 fuv = (vWorldP.xz + nW.xz * 0.55 - uFieldMin) * uFieldInv;
  vec4 fld = texture2D(uField, fuv) * 48.0 - 6.0;
  float inF = step(0.0, fuv.x) * step(fuv.x, 1.0) * step(0.0, fuv.y) * step(fuv.y, 1.0);
  float occS = clamp((fld.r - vWorldP.y) * 0.75, 0.0, 1.0), occL = clamp((fld.g - vWorldP.y) * 0.16, 0.0, 1.0);
  float ao = mix(1.0, (1.0 - 0.52 * occS) * (1.0 - 0.38 * occL), inF * uAOAmount);
  float sunVis = 1.0 - uFieldShadow * inF * smoothstep(0.15, 0.5, fld.b - vWorldP.y);
  float cloudVis = 1.0 - uCloud * smoothstep(0.35, 0.75, loomNoise(vWorldP.xz * 0.035 + vec2(uTime * 0.03, uTime * 0.012)));
  reflectedLight.indirectDiffuse *= ao;
  reflectedLight.directDiffuse *= sunVis * cloudVis * mix(1.0, ao, 0.8);
  reflectedLight.indirectDiffuse += diffuseColor.rgb * uFlash * (0.25 + 0.35 * max(nW.y, 0.0));`,
          )
          .replace(
            '#include <opaque_fragment>',
            `outgoingLight = mix(outgoingLight, diffuseColor.rgb * uGlowBoost, vGlow);
  if (uHi > 0.0) { vec3 vv = normalize(cameraPosition - vWorldP); outgoingLight += uHi * (0.07 + 0.32 * pow(1.0 - max(dot(nW, vv), 0.0), 3.0)) * vec3(1.0, 0.96, 0.86); }
#include <opaque_fragment>`,
          )
          .replace('#include <tonemapping_fragment>', 'gl_FragColor.rgb = loomGrade(loomFog(gl_FragColor.rgb, vWorldP));');
    };
    mat.customProgramCacheKey = () => `vox2${scroll ? 's' : ''}`;
    return mat;
  };
  const m: VoxelMaterials = {
    solid: patch(new THREE.MeshLambertMaterial({ vertexColors: true })),
    solidInstanced: patch(new THREE.MeshLambertMaterial({ vertexColors: true })),
    glass: patch(new THREE.MeshLambertMaterial({ vertexColors: true, transparent: true, opacity: 0.42, depthWrite: false })),
    water: patch(new THREE.MeshLambertMaterial({ vertexColors: true, transparent: true, opacity: 0.9 }), true),
    cloud: patch(new THREE.MeshLambertMaterial({ vertexColors: true, transparent: true, opacity: 0.9, depthFunc: THREE.LessEqualDepth })),
    cloudDepth: new THREE.MeshBasicMaterial({ colorWrite: false }),
    highlight: patch(new THREE.MeshLambertMaterial({ vertexColors: true }), false, 1),
    U,
    dispose() {
      for (const x of [m.solid, m.solidInstanced, m.glass, m.water, m.cloud, m.cloudDepth, m.highlight]) x.dispose();
    },
  };
  return m;
}
