// The light field: the town seen from straight above, baked on the CPU when the town is built (and again when a
// home changes or the sun turns). One 512² RGBA8 texture over the island, 1 MB. Each texel holds heights:
//   r: height blurred over about 1 m    -> contact shade where things meet (a wall's foot, under a canopy)
//   g: height blurred over about 3 m    -> broad sky occlusion (streets between houses, the middle of a wood)
//   b: the sun's shadow line            -> how high the shadow reaches here (the Low tier's sun shadows)
//   a: raw height                       -> water depth for the sea's colour and its foam line
// A surface compares its own height with these in one texture read, so a merged 48 m lawn with four vertices still
// gets soft occlusion that vertex colours could not give it.
import * as THREE from 'three';
import type { VoxelUniforms } from './shader';

export const FIELD_N = 512;
/** Heights are stored from LO to LO + RANGE metres. */
export const FIELD_LO = -6;
export const FIELD_RANGE = 48;

const enc = (h: number) => Math.max(0, Math.min(255, Math.round(((h - FIELD_LO) / FIELD_RANGE) * 255)));
const V = new THREE.Vector3(),
  W = new THREE.Matrix4(),
  I = new THREE.Matrix4();

export class LightField {
  readonly texture: THREE.DataTexture;
  private readonly data = new Uint8Array(FIELD_N * FIELD_N * 4);
  private readonly H = new Float32Array(FIELD_N * FIELD_N);
  private readonly S = new Float32Array(FIELD_N * FIELD_N);
  private readonly R = new Float32Array(FIELD_N * FIELD_N);
  private readonly G = new Float32Array(FIELD_N * FIELD_N);
  private readonly tmp = new Float32Array(FIELD_N * FIELD_N);
  /** The statics' heights, stamped once per world: their CPU copies are released after upload. */
  private statics: Float32Array | null = null;
  private x0 = -80;
  private z0 = -80;
  private size = 160;
  bakes = 0;
  bakeMs = 0;

  constructor(private readonly U: VoxelUniforms) {
    this.texture = new THREE.DataTexture(this.data, FIELD_N, FIELD_N, THREE.RGBAFormat, THREE.UnsignedByteType);
    this.texture.magFilter = this.texture.minFilter = THREE.LinearFilter;
    this.texture.generateMipmaps = false;
    this.texture.wrapS = this.texture.wrapT = THREE.ClampToEdgeWrapping;
    U.field.value = this.texture;
  }

  private get cell() {
    return this.size / FIELD_N;
  }

  /** Covers the square from (x0, z0) with sides `size` metres; forgets the statics. */
  cover(x0: number, z0: number, size: number) {
    this.x0 = x0;
    this.z0 = z0;
    this.size = size;
    this.statics = null;
    this.U.fieldMin.value.set(x0, z0);
    this.U.fieldInv.value = 1 / size;
  }

  /** Bakes the field: `statics` (the world's chunks) only the first time after `cover`, `dynamics` every time. */
  bake(statics: THREE.Mesh[], dynamics: THREE.Mesh[], sunDir: THREE.Vector3) {
    const t0 = performance.now();
    if (!this.statics) {
      this.statics = new Float32Array(FIELD_N * FIELD_N).fill(FIELD_LO);
      for (const m of statics) this.stamp(this.statics, m);
    }
    this.H.set(this.statics);
    for (const m of dynamics) this.stamp(this.H, m);
    this.blur(this.H, this.R, 3);
    this.blur(this.H, this.G, 10);
    this.sweep(sunDir);
    this.pack(true);
    this.bakeMs = +(performance.now() - t0).toFixed(1);
    this.bakes++;
  }

  /** The sun moved: only the shadow line changes. */
  sun(sunDir: THREE.Vector3) {
    if (!this.bakes) return;
    this.sweep(sunDir);
    this.pack(false);
  }

  /** The highest surface near (x, z) that is still below `feet`, so blob shadows sit on floors, not desks. */
  groundUnder(x: number, z: number, feet: number, fallback: number) {
    if (!this.bakes) return fallback;
    let best = -Infinity;
    for (const [dx, dz] of [[0, 0], [0.3, 0], [-0.3, 0], [0, 0.3], [0, -0.3]]) {
      const cx = Math.round((x + dx - this.x0) / this.cell - 0.5),
        cz = Math.round((z + dz - this.z0) / this.cell - 0.5);
      if (cx < 0 || cz < 0 || cx >= FIELD_N || cz >= FIELD_N) continue;
      const h = this.H[cz * FIELD_N + cx];
      if (h <= feet && h > best) best = h;
    }
    return best > -Infinity ? best : fallback;
  }

  /** The upward faces of a mesh (and each instance) as grid cells, keeping the highest. */
  private stamp(grid: Float32Array, mesh: THREE.Mesh) {
    const g = mesh.geometry,
      pos = g.attributes.position as THREE.BufferAttribute | undefined,
      nor = g.attributes.normal as THREE.BufferAttribute | undefined,
      idx = g.index;
    if (!pos?.array.length || !nor || !idx?.array.length) return;
    mesh.updateWorldMatrix(true, false);
    const inst = mesh instanceof THREE.InstancedMesh ? mesh : null;
    const N = FIELD_N,
      cell = this.cell;
    for (let k = 0; k < (inst ? inst.count : 1); k++) {
      W.copy(mesh.matrixWorld);
      if (inst) {
        inst.getMatrixAt(k, I);
        // a hidden instance is scaled to nothing
        if (I.elements[0] === 0 && I.elements[5] === 0) continue;
        W.multiply(I);
      }
      const e = W.elements,
        ia = idx.array,
        pa = pos.array;
      // every quad is two triangles over four vertices in a row
      for (let q = 0; q < ia.length; q += 6) {
        const b = ia[q];
        if (nor.getY(b) < 0.5) continue;
        let x0 = Infinity,
          x1 = -Infinity,
          z0 = Infinity,
          z1 = -Infinity,
          y = -Infinity;
        for (let j = 0; j < 4; j++) {
          const o = (b + j) * 3;
          V.set(pa[o], pa[o + 1], pa[o + 2]);
          const wx = e[0] * V.x + e[4] * V.y + e[8] * V.z + e[12],
            wy = e[1] * V.x + e[5] * V.y + e[9] * V.z + e[13],
            wz = e[2] * V.x + e[6] * V.y + e[10] * V.z + e[14];
          x0 = Math.min(x0, wx);
          x1 = Math.max(x1, wx);
          z0 = Math.min(z0, wz);
          z1 = Math.max(z1, wz);
          y = Math.max(y, wy);
        }
        const cx0 = Math.max(0, Math.ceil((x0 - this.x0) / cell - 0.5)),
          cx1 = Math.min(N - 1, Math.floor((x1 - this.x0) / cell - 0.5));
        const cz0 = Math.max(0, Math.ceil((z0 - this.z0) / cell - 0.5)),
          cz1 = Math.min(N - 1, Math.floor((z1 - this.z0) / cell - 0.5));
        for (let cz = cz0; cz <= cz1; cz++) for (let cx = cx0, r = cz * N; cx <= cx1; cx++) if (grid[r + cx] < y) grid[r + cx] = y;
      }
    }
  }

  /** A box blur of radius r along x then z, twice, which looks Gaussian enough. */
  private blur(src: Float32Array, dst: Float32Array, r: number) {
    const N = FIELD_N,
      t = this.tmp,
      cl = (v: number) => Math.min(N - 1, Math.max(0, v));
    dst.set(src);
    for (let p = 0; p < 2; p++) {
      for (let z = 0; z < N; z++) {
        const o = z * N;
        let s = 0;
        for (let x = -r; x <= r; x++) s += dst[o + cl(x)];
        for (let x = 0; x < N; x++) {
          t[o + x] = s / (2 * r + 1);
          s += dst[o + cl(x + r + 1)] - dst[o + cl(x - r)];
        }
      }
      for (let x = 0; x < N; x++) {
        let s = 0;
        for (let z = -r; z <= r; z++) s += t[cl(z) * N + x];
        for (let z = 0; z < N; z++) {
          dst[z * N + x] = s / (2 * r + 1);
          s += t[cl(z + r + 1) * N + x] - t[cl(z - r) * N + x];
        }
      }
    }
  }

  /** The sun's shadow line in one sweep away from the sun: a cell's shadow height is the higher of its own height
   *  and its sunward neighbour's shadow, lowered by the sun's slope over one step. */
  private sweep(dir: THREE.Vector3) {
    const N = FIELD_N,
      H = this.H,
      S = this.S;
    const hl = Math.hypot(dir.x, dir.z) || 1e-6,
      slope = dir.y / hl;
    if (dir.y <= 0.02) {
      S.fill(FIELD_LO + FIELD_RANGE);
      return;
    }
    const major = Math.abs(dir.x) >= Math.abs(dir.z);
    const sa = Math.sign(major ? dir.x : dir.z) || 1,
      minor = (major ? dir.z : dir.x) / Math.abs(major ? dir.x : dir.z),
      drop = this.cell * Math.hypot(1, minor) * slope;
    const at = (a: number, b: number) => (major ? b * N + a : a * N + b);
    for (let s = 0; s < N; s++) {
      const a = sa > 0 ? N - 1 - s : s,
        pa = a + sa;
      for (let b = 0; b < N; b++) {
        const h = H[at(a, b)];
        if (pa < 0 || pa >= N) {
          S[at(a, b)] = h;
          continue;
        }
        const fb = b + minor,
          b0 = Math.floor(fb),
          t = fb - b0;
        const s0 = b0 >= 0 && b0 < N ? S[at(pa, b0)] : FIELD_LO,
          s1 = b0 + 1 >= 0 && b0 + 1 < N ? S[at(pa, b0 + 1)] : FIELD_LO;
        S[at(a, b)] = Math.max(h, s0 + (s1 - s0) * t - drop);
      }
    }
  }

  private pack(all: boolean) {
    const d = this.data;
    for (let i = 0, o = 0; i < FIELD_N * FIELD_N; i++, o += 4) {
      if (all) {
        d[o] = enc(this.R[i]);
        d[o + 1] = enc(this.G[i]);
        d[o + 3] = enc(this.H[i]);
      }
      d[o + 2] = enc(this.S[i]);
    }
    this.texture.needsUpdate = true;
  }

  dispose() {
    this.texture.dispose();
  }
}
