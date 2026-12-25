// The smooth look's residents: small instanced figures from the district, and up close (the street tier) the
// office's full characters, at most MAX_FULL, each its own rig.
import * as THREE from 'three';
import { CSS2DObject } from 'three/addons/renderers/CSS2DRenderer.js';
import { RigCache, disposeRig, makeRig, type Rig } from '../characters';
import { lookOf } from '../look';
import { disposeKit, makeGeometries, makeMaterials, type Kit } from '../materials';
import { poseTargets } from '../motion';
import { makeTextures } from '../textures';
import { Figures } from './figures';
import { RIG_POSE } from './poses';
import { MAX_FULL, type ResidentNode } from './spec';

interface Full {
  rig: Rig;
  node: ResidentNode;
  phase: number;
}

export class ToyPeople {
  readonly group = new THREE.Group();
  private figures: Figures;
  private kit: Kit;
  private cache = new RigCache();
  private full = new Map<string, Full>();

  constructor(capacity: number) {
    this.figures = new Figures(capacity);
    this.group.add(this.figures.group);
    const tex = makeTextures();
    this.kit = { T: tex, M: makeMaterials(tex), G: makeGeometries() } as Kit;
  }

  sync(nodes: Iterable<ResidentNode>, reduced: boolean) {
    const list = [...nodes];
    this.figures.sync(list);
    const want = list.filter((n) => n.lod === 2).slice(0, MAX_FULL);
    const keep = new Set(want.map((n) => n.key));
    for (const [k, f] of this.full)
      if (!keep.has(k)) {
        this.drop(f);
        this.full.delete(k);
      }
    for (const n of want) {
      let f = this.full.get(n.key);
      if (!f) {
        const kind = n.kind === 'helper' ? n.role ?? 'builder' : undefined;
        const rig = makeRig(this.kit, this.cache, lookOf(n.name, n.hue, kind), kind);
        // the town draws its own tags: the rig's are taken off
        const own: CSS2DObject[] = [];
        rig.root.traverse((o) => o instanceof CSS2DObject && own.push(o));
        for (const o of own) {
          o.element.remove();
          o.removeFromParent();
        }
        // the town's shadows are drawn once; a moving character keeps its own soft blob instead
        rig.root.traverse((o) => (o.castShadow = false));
        this.group.add(rig.root);
        f = { rig, node: n, phase: (n.seed % 1000) / 100 };
        this.full.set(n.key, f);
      }
      f.node = n;
      f.rig.root.position.set(n.x, 0, n.z);
      f.rig.root.rotation.y = n.yaw;
      f.rig.root.scale.setScalar(f.rig.scale);
      this.pose(f, 0, reduced);
    }
  }

  animate(t: number, reduced: boolean) {
    for (const f of this.full.values()) this.pose(f, t, reduced);
  }

  get fullCount() {
    return this.full.size;
  }

  private pose(f: Full, t: number, reduced: boolean) {
    const r = f.rig;
    const T = poseTargets(RIG_POSE[f.node.pose], t + f.phase, r.scale, reduced);
    r.body.position.y = T.body;
    r.torso.rotation.x = T.torsoX;
    r.head.rotation.x = T.headX;
    r.head.rotation.z = T.headZ;
    r.armL.rotation.set(T.aLx, 0, T.aLz);
    r.armR.rotation.set(T.aRx, 0, T.aRz);
    r.legL.t.rotation.x = T.lLt;
    r.legR.t.rotation.x = T.lRt;
    r.legL.k.rotation.x = T.lLk;
    r.legR.k.rotation.x = T.lRk;
  }

  private drop(f: Full) {
    f.rig.root.removeFromParent();
    this.cache.release(f.rig.look, f.rig.kind);
    disposeRig(f.rig);
  }

  dispose() {
    for (const f of this.full.values()) this.drop(f);
    this.full.clear();
    this.figures.dispose();
    this.cache.dispose();
    disposeKit(this.kit);
  }
}
