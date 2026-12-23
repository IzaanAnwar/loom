// A box mesher that merges any number of boxes into chunk meshes, and the materials that draw them. Each vertex
// carries a tile (its atlas cell), a world-space uv (16 texels a metre), a colour (tint and contact shade) and a
// glow (0 lit by the sun, 1 lit from inside). Marked ranges can be rewritten later: windows, lanterns, desk lamps.
import * as THREE from 'three';
import { N, TILE } from './atlas';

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

const FACES: Record<Face, { n: [number, number, number]; c: (b: Box) => [number, number, number][]; uv: (p: [number, number, number]) => [number, number] }> = {
  px: { n: [1, 0, 0], c: (b) => [[b[3], b[1], b[5]], [b[3], b[1], b[2]], [b[3], b[4], b[2]], [b[3], b[4], b[5]]], uv: (p) => [-p[2], p[1]] },
  nx: { n: [-1, 0, 0], c: (b) => [[b[0], b[1], b[2]], [b[0], b[1], b[5]], [b[0], b[4], b[5]], [b[0], b[4], b[2]]], uv: (p) => [p[2], p[1]] },
  py: { n: [0, 1, 0], c: (b) => [[b[0], b[4], b[5]], [b[3], b[4], b[5]], [b[3], b[4], b[2]], [b[0], b[4], b[2]]], uv: (p) => [p[0], -p[2]] },
  ny: { n: [0, -1, 0], c: (b) => [[b[0], b[1], b[2]], [b[3], b[1], b[2]], [b[3], b[1], b[5]], [b[0], b[1], b[5]]], uv: (p) => [p[0], p[2]] },
  pz: { n: [0, 0, 1], c: (b) => [[b[0], b[1], b[5]], [b[3], b[1], b[5]], [b[3], b[4], b[5]], [b[0], b[4], b[5]]], uv: (p) => [p[0], p[1]] },
  nz: { n: [0, 0, -1], c: (b) => [[b[3], b[1], b[2]], [b[0], b[1], b[2]], [b[0], b[4], b[2]], [b[3], b[4], b[2]]], uv: (p) => [-p[0], p[1]] },
};
const ALL: Face[] = ['px', 'nx', 'py', 'ny', 'pz', 'nz'];
const SIDES = new Set<Face>(['px', 'nx', 'pz', 'nz']);
const C = new THREE.Color();

export function tileOf(tiles: Tiles, f: Face): string | undefined {
  if (typeof tiles === 'string') return tiles;
  return tiles[f] ?? (f === 'py' ? tiles.top : f === 'ny' ? tiles.bottom ?? tiles.top : tiles.side) ?? tiles.all;
}

class Bucket {
  p: number[] = [];
  n: number[] = [];
  c: number[] = [];
  uv: number[] = [];
  t: number[] = [];
  g: number[] = [];
  i: number[] = [];
  get count() {
    return this.p.length / 3;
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

  private bucket(cx: number, cz: number): [string, Bucket] {
    const k = this.forced ?? (this.chunk ? `${Math.floor(cx / this.chunk)},${Math.floor(cz / this.chunk)}` : '0');
    let b = this.buckets.get(k);
    if (!b) this.buckets.set(k, (b = new Bucket()));
    return [k, b];
  }

  /** The box from (x0, y0, z0) to (x1, y1, z1) in the current frame. */
  box(x0: number, y0: number, z0: number, x1: number, y1: number, z1: number, tiles: Tiles, color = '#ffffff', o: BoxOpts = {}) {
    const b: Box = [Math.min(x0, x1) + this.ox, Math.min(y0, y1) + this.oy, Math.min(z0, z1) + this.oz, Math.max(x0, x1) + this.ox, Math.max(y0, y1) + this.oy, Math.max(z0, z1) + this.oz];
    const [, bk] = this.bucket((b[0] + b[3]) / 2, (b[2] + b[5]) / 2);
    C.set(color);
    const base3 = [C.r, C.g, C.b];
    const ao = o.ao ?? 0.84,
      glow = o.glow ?? 0,
      sc = o.uvScale ?? 1;
    const asksBottom = typeof tiles === 'object' && !!(tiles.bottom || tiles.ny);
    for (const f of o.faces ?? ALL) {
      if (o.skip?.includes(f)) continue;
      // the camera never looks up: undersides are left out unless a box asks for one (eaves, overhangs)
      if (f === 'ny' && !o.faces && !asksBottom) continue;
      const tn = tileOf(tiles, f);
      if (!tn) continue;
      const tl = tn === 'sign' ? [-1, -1] : TILE[tn];
      if (!tl) throw new Error(`no tile ${tn}`);
      const F = FACES[f],
        cs = F.c(b),
        start = bk.count,
        side = SIDES.has(f);
      const fc = o.colors?.[f];
      const [cr, cg, cb] = fc ? (C.set(fc), [C.r, C.g, C.b]) : base3;
      cs.forEach((p, k) => {
        bk.p.push(p[0], p[1], p[2]);
        bk.n.push(...F.n);
        const s = side && k < 2 ? ao : 1;
        bk.c.push(cr * s, cg * s, cb * s);
        bk.t.push(tl[0], tl[1]);
        bk.g.push(glow);
        if (o.rect) bk.uv.push(k === 0 || k === 3 ? o.rect[0] : o.rect[2], k < 2 ? o.rect[1] : o.rect[3]);
        else if (o.fit) bk.uv.push(k === 0 || k === 3 ? 0 : 1, k < 2 ? 0 : 1);
        else {
          const uv = F.uv(p);
          bk.uv.push(uv[0] * sc, uv[1] * sc);
        }
      });
      bk.i.push(start, start + 1, start + 2, start, start + 2, start + 3);
    }
    return this;
  }

  /** The boxes `fn` adds, as a range that can be switched later. */
  mark(fn: () => void): Mark {
    const prev = this.forced;
    this.forced = prev ?? 'm';
    const [key, b] = this.bucket(0, 0),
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
      g.setAttribute('position', new THREE.Float32BufferAttribute(b.p, 3));
      g.setAttribute('normal', new THREE.Float32BufferAttribute(b.n, 3));
      g.setAttribute('color', new THREE.Float32BufferAttribute(b.c, 3));
      g.setAttribute('uv', new THREE.Float32BufferAttribute(b.uv, 2));
      g.setAttribute('tile', new THREE.Float32BufferAttribute(b.t, 2));
      g.setAttribute('glow', new THREE.Float32BufferAttribute(b.g, 1));
      g.setIndex(b.count > 65535 ? new THREE.Uint32BufferAttribute(b.i, 1) : new THREE.Uint16BufferAttribute(b.i, 1));
      g.computeBoundingSphere();
      g.computeBoundingBox();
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
  glass: THREE.MeshLambertMaterial;
  water: THREE.MeshLambertMaterial;
  cloud: THREE.MeshLambertMaterial;
  /** Night lifts every glowing face by this much; time scrolls the water. */
  glowBoost: { value: number };
  time: { value: number };
  dispose(): void;
}

/** The block materials over one atlas and one sign sheet. */
export function makeMaterials(atlas: THREE.Texture, signs: THREE.Texture): VoxelMaterials {
  const glowBoost = { value: 1 },
    time = { value: 0 };
  const patch = (mat: THREE.MeshLambertMaterial, scroll = false) => {
    mat.onBeforeCompile = (sh) => {
      Object.assign(sh.uniforms, { uAtlas: { value: atlas }, uSigns: { value: signs }, uGlowBoost: glowBoost, uTime: time });
      sh.vertexShader = 'attribute vec2 tile;\nattribute float glow;\nvarying vec2 vTile;\nvarying vec2 vTUv;\nvarying float vGlow;\n' + sh.vertexShader.replace('#include <uv_vertex>', '#include <uv_vertex>\n vTile = tile; vTUv = uv; vGlow = glow;');
      sh.fragmentShader =
        'uniform sampler2D uAtlas;\nuniform sampler2D uSigns;\nuniform float uGlowBoost;\nuniform float uTime;\nvarying vec2 vTile;\nvarying vec2 vTUv;\nvarying float vGlow;\n' +
        sh.fragmentShader
          .replace(
            '#include <map_fragment>',
            `
  vec4 texel;
  if (vTile.x < -0.5) { texel = texture2D(uSigns, vTUv); }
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
          .replace('#include <opaque_fragment>', 'outgoingLight = mix(outgoingLight, diffuseColor.rgb * uGlowBoost, vGlow);\n#include <opaque_fragment>');
    };
    mat.customProgramCacheKey = () => `vox${scroll ? 's' : ''}`;
    return mat;
  };
  const m: VoxelMaterials = {
    solid: patch(new THREE.MeshLambertMaterial({ vertexColors: true })),
    glass: patch(new THREE.MeshLambertMaterial({ vertexColors: true, transparent: true, opacity: 0.42, depthWrite: false })),
    water: patch(new THREE.MeshLambertMaterial({ vertexColors: true, transparent: true, opacity: 0.9 }), true),
    cloud: patch(new THREE.MeshLambertMaterial({ vertexColors: true, transparent: true, opacity: 0.95 })),
    glowBoost,
    time,
    dispose() {
      for (const x of [m.solid, m.glass, m.water, m.cloud]) x.dispose();
    },
  };
  return m;
}
