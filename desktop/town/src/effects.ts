// Short-lived things in the room: envelopes on an arc, broadcast rings, dust after a drop, the dotted trail
// ahead of a walker, and the glows that mark where a carried roommate can land.
import * as THREE from 'three';
import { pathLength, pathPoint, type Point } from './layout';
import type { Kit } from './materials';

const TRAIL_DOTS = 300;

export interface Envelope {
  mesh: THREE.Group;
  from: () => THREE.Vector3;
  to: () => THREE.Vector3;
  t: number;
  done?: boolean;
  land?: () => void;
}

export interface Ring {
  mesh: THREE.Mesh;
  mat: THREE.MeshBasicMaterial;
  r: number;
  at: Point;
  /** Who hears it, in loom's hearing order, and where each one is. */
  order: { hop(): void; at(): Point }[];
  heard: Set<number>;
}

interface Dust {
  parts: THREE.Mesh[];
  mat: THREE.MeshBasicMaterial;
  at: Point;
  t: number;
}

export class Effects {
  envelopes: Envelope[] = [];
  rings: Ring[] = [];
  private dust: Dust[] = [];
  private trail: THREE.InstancedMesh;
  private glows: THREE.Mesh[] = [];
  private target: THREE.Mesh;
  private lines: THREE.Line[] = [];
  private m4 = new THREE.Matrix4();

  constructor(
    private readonly kit: Kit,
    private readonly scene: THREE.Scene,
  ) {
    this.trail = new THREE.InstancedMesh(kit.G.dot, kit.M.trail, TRAIL_DOTS);
    this.trail.renderOrder = 2;
    this.trail.frustumCulled = false;
    this.trail.count = 0;
    scene.add(this.trail);
    this.target = new THREE.Mesh(kit.G.plane, kit.M.accentRing);
    this.target.renderOrder = 2;
    this.target.visible = false;
    scene.add(this.target);
  }

  envelope(from: () => THREE.Vector3, to: () => THREE.Vector3, owner: boolean, land?: () => void) {
    const { G, M } = this.kit;
    const mat = owner ? M.envelopeOwner : M.envelope;
    const mesh = new THREE.Group();
    const body = new THREE.Mesh(G.box, mat);
    body.scale.set(0.34, 0.03, 0.24);
    const flap = new THREE.Mesh(G.box, mat);
    flap.position.set(0, 0.02, -0.03);
    flap.rotation.y = Math.PI / 4;
    flap.scale.set(0.2, 0.02, 0.2);
    mesh.add(body, flap);
    this.scene.add(mesh);
    this.envelopes.push({ mesh, from, to, t: 0, land });
  }

  ring(at: Point, order: Ring['order']) {
    const mat = this.kit.M.ring.clone();
    const mesh = new THREE.Mesh(new THREE.RingGeometry(0.92, 1, 64).rotateX(-Math.PI / 2), mat);
    mesh.position.set(at.x, 0.03, at.z);
    this.scene.add(mesh);
    this.rings.push({ mesh, mat, r: 0.2, at, order, heard: new Set() });
  }

  puff(at: Point) {
    const mat = new THREE.MeshBasicMaterial({ color: '#EFE6D8', transparent: true, opacity: 0.8, depthWrite: false });
    const parts = Array.from({ length: 9 }, () => {
      const m = new THREE.Mesh(this.kit.G.sphere, mat);
      this.scene.add(m);
      return m;
    });
    this.dust.push({ parts, mat, at, t: 0 });
  }

  /** The pods a carried roommate can land on glow; the one under the pointer glows strongly with a dashed rim. */
  showPods(lots: Point[] | null) {
    for (const g of this.glows) {
      this.scene.remove(g);
      (g.material as THREE.Material).dispose();
    }
    this.glows = [];
    this.target.visible = false;
    if (!lots) return;
    for (const l of lots) {
      const rim = new THREE.Mesh(this.kit.G.plane, this.kit.M.accentRing.clone());
      (rim.material as THREE.MeshBasicMaterial).opacity = 0.3;
      rim.renderOrder = 2;
      rim.position.set(l.x, 0.018, l.z - 0.35);
      rim.scale.set(5.5, 1, 5.5);
      const glow = new THREE.Mesh(this.kit.G.plane, this.kit.M.pool.clone());
      const gm = glow.material as THREE.MeshBasicMaterial;
      gm.color.set('#5AB0FF');
      gm.opacity = 0.16;
      glow.renderOrder = 1;
      glow.position.set(l.x, 0.014, l.z - 0.35);
      glow.scale.set(6, 1, 6);
      glow.userData.at = l;
      this.scene.add(rim, glow);
      this.glows.push(rim, glow);
    }
  }

  /** Marks the pod under the pointer, with dashed lines to the roommates it would hear first. */
  aim(lot: Point, hears: Point[]) {
    this.target.position.set(lot.x, 0.02, lot.z - 0.35);
    this.target.scale.set(5.5, 1, 5.5);
    this.target.visible = true;
    for (const g of this.glows) if (g.userData.at) (g.material as THREE.MeshBasicMaterial).opacity = g.userData.at === lot ? 0.6 : 0.16;
    for (const l of this.lines) {
      this.scene.remove(l);
      l.geometry.dispose();
      (l.material as THREE.Material).dispose();
    }
    this.lines = hears.slice(0, 2).map((b, i) => {
      const geo = new THREE.BufferGeometry().setFromPoints([new THREE.Vector3(lot.x, 0.04, lot.z), new THREE.Vector3(b.x, 0.04, b.z)]);
      const line = new THREE.Line(geo, new THREE.LineDashedMaterial({ color: '#0A84FF', dashSize: 0.4, gapSize: 0.25, transparent: true, opacity: 0.9 - i * 0.3 }));
      line.computeLineDistances();
      this.scene.add(line);
      return line;
    });
  }

  clearAim() {
    this.aim({ x: 0, z: 0 }, []);
    this.target.visible = false;
  }

  /** Dots ahead of each walker that leaves a trail, pulsing toward where it goes. */
  trails(walks: { pts: Point[]; d: number; color: THREE.Color }[], t: number, reduced: boolean) {
    let n = 0;
    for (const w of walks) {
      const len = pathLength(w.pts);
      for (let d = Math.ceil((w.d + 0.6) / 0.42) * 0.42; d < len - 0.2 && n < TRAIL_DOTS; d += 0.42) {
        const p = pathPoint(w.pts, d);
        const pulse = reduced ? 1 : 0.8 + 0.35 * Math.max(0, Math.sin(d * 1.2 - t * 6));
        this.m4.makeScale(pulse, 1, pulse).setPosition(p.x, 0.03, p.z);
        this.trail.setMatrixAt(n, this.m4);
        this.trail.setColorAt(n, w.color);
        n++;
      }
    }
    this.trail.count = n;
    this.trail.instanceMatrix.needsUpdate = true;
    if (this.trail.instanceColor) this.trail.instanceColor.needsUpdate = true;
  }

  /** Advances envelopes, rings and dust; true while any of them is still moving. */
  step(dt: number, reduced: boolean): boolean {
    for (const e of this.envelopes) {
      const a = e.from(),
        b = e.to();
      const d = a.distanceTo(b),
        dur = reduced ? 0.01 : 0.7 + d / 16;
      e.t += dt / dur;
      const t = Math.min(1, e.t),
        u = t * t * (3 - 2 * t);
      e.mesh.position.lerpVectors(a, b, u);
      e.mesh.position.y += Math.sin(u * Math.PI) * (1.2 + d * 0.12);
      e.mesh.rotation.y = Math.atan2(b.x - a.x, b.z - a.z);
      e.mesh.rotation.z = Math.sin(u * Math.PI * 2) * 0.3;
      if (e.t >= 1 && !e.done) {
        e.done = true;
        e.land?.();
        this.scene.remove(e.mesh);
      }
    }
    this.envelopes = this.envelopes.filter((e) => !e.done);
    for (const r of this.rings) {
      r.r += dt * (reduced ? 999 : 11);
      r.mesh.scale.set(r.r, 1, r.r);
      r.mat.opacity = Math.max(0, 0.85 - r.r / 26);
      r.order.forEach((o, i) => {
        if (r.heard.has(i)) return;
        const p = o.at();
        if (Math.hypot(p.x - r.at.x, p.z - r.at.z) <= r.r) {
          r.heard.add(i);
          o.hop();
        }
      });
    }
    for (const r of this.rings.filter((r) => r.mat.opacity <= 0)) {
      this.scene.remove(r.mesh);
      r.mesh.geometry.dispose();
      r.mat.dispose();
    }
    this.rings = this.rings.filter((r) => r.mat.opacity > 0);
    for (const d of this.dust) {
      d.t += dt;
      const u = Math.min(1, d.t / 0.7);
      d.parts.forEach((m, k) => {
        const a = (k / d.parts.length) * Math.PI * 2;
        m.position.set(d.at.x + Math.cos(a) * (0.3 + u * 0.9), 0.08 + u * 0.35, d.at.z + Math.sin(a) * (0.3 + u * 0.9));
        m.scale.setScalar(0.12 + u * 0.18);
      });
      d.mat.opacity = 0.75 * (1 - u);
      if (u >= 1) {
        for (const m of d.parts) this.scene.remove(m);
        d.mat.dispose();
      }
    }
    this.dust = this.dust.filter((d) => d.t < 0.7);
    return this.envelopes.length + this.rings.length + this.dust.length > 0;
  }

  /** Whether an envelope, a ring or dust is still moving. */
  get moving(): boolean {
    return this.envelopes.length + this.rings.length + this.dust.length > 0;
  }

  dispose() {
    this.showPods(null);
    this.clearAim();
    for (const e of this.envelopes) this.scene.remove(e.mesh);
    for (const r of this.rings) {
      this.scene.remove(r.mesh);
      r.mesh.geometry.dispose();
      r.mat.dispose();
    }
    for (const d of this.dust) {
      for (const m of d.parts) this.scene.remove(m);
      d.mat.dispose();
    }
    this.envelopes = [];
    this.rings = [];
    this.dust = [];
    this.trail.dispose();
  }
}
