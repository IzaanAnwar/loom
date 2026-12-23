// The town on screen: one three.js renderer over the static world, the homes, the instanced district figures
// and up to 24 full characters, with DOM labels on top. It draws on demand: a frame when something changed, the
// camera moves or a full character is on screen and motion is allowed; nothing at rest.
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { CSS2DObject, CSS2DRenderer } from 'three/addons/renderers/CSS2DRenderer.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { RigCache, disposeRig, makeRig, type Rig } from '../characters';
import { lookOf } from '../look';
import { disposeKit, makeGeometries, makeMaterials, type Kit } from '../materials';
import { poseTargets, type Pose as RigPose } from '../motion';
import { makeTextures } from '../textures';
import { Figures } from './figures';
import { Homes } from './homes';
import { disposeTownKit, makeTownKit, type TownKit } from './kit';
import { Labels, type Target } from './labels';
import { Weather } from './weather';
import { islandCentreZ, layoutOf, lotsOf, nearestLot, padSize, type TownLayout } from './layout';
import type { TownModel } from './model';
import { PickGrid, type Pickable } from './pick';
import { FAR_M, MAX_FULL, specOf, type Lod, type Pose, type ResidentNode, type SceneSpec } from './spec';
import { disposeWorld, buildWorld, drawEveryone, drawOwnerBoard, setTank, type WorldParts } from './world';

export type View = { kind: 'city' } | { kind: 'district'; id: string } | { kind: 'home'; id: string };

export interface StageOptions {
  night: boolean;
  reduced: boolean;
  /** Keep the drawn frame readable (screenshots); off in the app. */
  capture?: boolean;
  onPick: (t: Target) => void;
  /** The owner dropped a session's home on a lot. */
  onDrop: (resident: string, district: string, x: number, z: number) => void;
  /** A drag started or ended: the page holds loom's own moves while one is live. */
  onCarry: (carrying: boolean) => void;
}

/** Ambient motion (typing, breathing) runs at this rate while full characters are on screen. */
const AMBIENT_MS = 1000 / 30;
const FLY_SECS = 1.1;

const RIG_POSE: Record<Pose, RigPose> = { type: 'type', lean: 'lean', sleep: 'sleep', wait: 'wait', door: 'wave', blocked: 'wait', away: 'sleep' };

interface Full {
  rig: Rig;
  node: ResidentNode;
  phase: number;
}

const PLANE = new THREE.Plane(new THREE.Vector3(0, 1, 0), 0);

export class TownStage {
  readonly renderer: THREE.WebGLRenderer;
  readonly labels = new CSS2DRenderer();
  readonly scene = new THREE.Scene();
  readonly camera = new THREE.PerspectiveCamera(26, 1, 1, 2000);
  readonly controls: OrbitControls;
  private kit: TownKit = makeTownKit();
  private rigKit: Kit;
  private cache = new RigCache();
  private pmrem: THREE.PMREMGenerator;
  private env: THREE.Texture;
  private sun = new THREE.DirectionalLight('#FFF1DC', 2.6);
  private hemi = new THREE.HemisphereLight('#CFE8FF', '#9CB77A', 1.0);
  private world: WorldParts | null = null;
  private worldKey = '';
  private homes: Homes;
  private figures: Figures;
  private words: Labels;
  private weather: Weather;
  private full = new Map<string, Full>();
  private tiers = new Map<string, Lod>();
  private spec: SceneSpec | null = null;
  private grid: PickGrid | null = null;
  layout: TownLayout | null = null;
  private model: TownModel | null = null;
  private dirty = true;
  private fly: { p0: THREE.Vector3; t0: THREE.Vector3; p1: THREE.Vector3; t1: THREE.Vector3; u: number } | null = null;
  private last = 0;
  private lastAmbient = 0;
  private t = 0;
  selected: string | null = null;
  view: View = { kind: 'city' };
  private carry: { id: string; district: string; lot: number } | null = null;
  /** Where a carried home would land: a lit pad on that lot. */
  private ghost = new THREE.Mesh(new THREE.PlaneGeometry(9.4, 13.4).rotateX(-Math.PI / 2), new THREE.MeshBasicMaterial({ color: '#0A84FF', transparent: true, opacity: 0.32, depthWrite: false, toneMapped: false }));
  /** Frames drawn, for tests. */
  drawn = 0;

  constructor(
    private readonly host: HTMLElement,
    private opts: StageOptions,
    capacity = 512,
  ) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true, preserveDrawingBuffer: !!opts.capture, powerPreference: 'high-performance' });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    this.renderer.setClearColor(0x000000, 0);
    this.renderer.shadowMap.enabled = true;
    this.renderer.shadowMap.type = THREE.PCFSoftShadowMap;
    this.renderer.shadowMap.autoUpdate = false;
    this.renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this.renderer.domElement.className = 'town-canvas';
    host.appendChild(this.renderer.domElement);
    this.labels.domElement.className = 'town-labels';
    host.appendChild(this.labels.domElement);
    this.pmrem = new THREE.PMREMGenerator(this.renderer);
    this.env = this.pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
    this.scene.environment = this.env;
    this.scene.fog = new THREE.Fog('#E8F3F6', 300, 900);
    this.sun.castShadow = true;
    this.sun.shadow.mapSize.set(2048, 2048);
    this.sun.shadow.bias = -0.0003;
    this.sun.shadow.normalBias = 0.05;
    this.scene.add(this.sun, this.sun.target, this.hemi);
    const tex = makeTextures();
    this.rigKit = { T: tex, M: makeMaterials(tex), G: makeGeometries() } as Kit;
    this.homes = new Homes(this.kit, 128);
    this.figures = new Figures(capacity);
    this.words = new Labels((t) => opts.onPick(t));
    this.weather = new Weather(this.kit);
    this.ghost.visible = false;
    this.ghost.renderOrder = 2;
    this.scene.add(this.weather.group, this.homes.group, this.figures.group, this.words.root, this.ghost);
    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.enableDamping = !opts.reduced;
    this.controls.dampingFactor = 0.08;
    this.controls.minPolarAngle = 0.3;
    this.controls.maxPolarAngle = 1.25;
    this.controls.minDistance = 6;
    this.controls.maxDistance = 420;
    this.controls.screenSpacePanning = false;
    this.controls.addEventListener('change', () => (this.dirty = true));
    this.bindPointer();
    this.resize();
  }

  /** Brings the scene to `model`. */
  setModel(model: TownModel) {
    this.model = model;
    const districts = [...model.districts.values()];
    const homesAt = [...model.residents.values()].filter((r) => r.kind === 'session' && r.lot);
    const key = JSON.stringify([districts, [...model.plaques.values()], homesAt.map((r) => [r.district, r.lot!.x])]);
    if (key !== this.worldKey) {
      if (this.world) {
        this.scene.remove(this.world.group);
        disposeWorld(this.world);
      }
      this.layout = layoutOf(districts);
      this.world = buildWorld(this.kit, this.layout, districts, [...model.plaques.values()], homesAt);
      this.scene.add(this.world.group);
      this.fitSun();
      const first = !this.worldKey;
      this.worldKey = key;
      // a new world takes the look (lights, night swaps) and draws its shadows once
      this.setLook(this.opts.night, this.opts.reduced);
      if (first) this.go(this.view, true);
    }
    drawOwnerBoard(this.world!.ownerBoard, model.summary.need_you);
    drawEveryone(this.world!.everyone, model.summary.everyone);
    if (model.summary.disk_free_gb !== undefined) setTank(this.world!.tank, model.summary.disk_free_gb);
    this.weather.sync(model, this.layout!);
    this.refresh();
  }

  /** Recomputes the scene from the model and the camera, and applies what changed. */
  private refresh() {
    if (!this.model || !this.layout) return;
    const cam = this.camera.position;
    this.spec = specOf(this.model, this.layout.places, { cam: { x: cam.x, y: cam.y, z: cam.z }, selected: this.selected, tiers: this.tiers });
    const spec = this.spec;
    for (const n of spec.residents.values()) this.tiers.set(n.key, n.lod);
    for (const k of this.tiers.keys()) if (!spec.residents.has(k)) this.tiers.delete(k);
    if (this.homes.sync(spec.homes, this.opts.night)) this.renderer.shadowMap.needsUpdate = true;
    this.figures.sync(spec.residents.values());
    this.syncFull(spec);
    this.words.sync(this.model, spec, this.layout.places, this.camDistance);
    this.grid = new PickGrid(this.pickables(spec));
    this.dirty = true;
  }

  /** Full characters for the residents in the street tier; the rest are freed. */
  private syncFull(spec: SceneSpec) {
    const want = [...spec.residents.values()].filter((n) => n.lod === 2).slice(0, MAX_FULL);
    const keep = new Set(want.map((n) => n.key));
    for (const [k, f] of this.full)
      if (!keep.has(k)) {
        this.dropFull(f);
        this.full.delete(k);
      }
    for (const n of want) {
      let f = this.full.get(n.key);
      if (!f) {
        const r = this.model!.residents.get(n.id)!;
        const kind = n.kind === 'helper' ? n.role ?? 'builder' : undefined;
        const look = lookOf(r.full_name ?? r.name, n.hue, kind);
        const rig = makeRig(this.rigKit, this.cache, look, kind);
        // the town draws its own tags: the rig's are taken off
        const own: CSS2DObject[] = [];
        rig.root.traverse((o) => o instanceof CSS2DObject && own.push(o));
        for (const o of own) {
          o.element.remove();
          o.removeFromParent();
        }
        // the town's shadows are drawn once; a moving character keeps its own soft blob instead
        rig.root.traverse((o) => (o.castShadow = false));
        this.scene.add(rig.root);
        f = { rig, node: n, phase: (n.seed % 1000) / 100 };
        this.full.set(n.key, f);
      }
      f.node = n;
      f.rig.root.position.set(n.x, 0, n.z);
      f.rig.root.rotation.y = n.yaw;
      f.rig.root.scale.setScalar(f.rig.scale);
      this.pose(f, 0);
    }
  }

  private dropFull(f: Full) {
    f.rig.root.removeFromParent();
    this.cache.release(f.rig.look, f.rig.kind);
    disposeRig(f.rig);
  }

  private pose(f: Full, t: number) {
    const r = f.rig;
    const T = poseTargets(RIG_POSE[f.node.pose], t + f.phase, r.scale, this.opts.reduced);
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

  private pickables(spec: SceneSpec): Pickable[] {
    const out: Pickable[] = [];
    for (const n of spec.residents.values()) out.push({ key: `resident:${n.id}`, x: n.x, z: n.z, r: n.kind === 'session' ? 1.1 : 0.9, rank: 3 });
    for (const h of spec.homes.values()) out.push({ key: `resident:${h.id}`, x: h.x, z: h.z - 3, r: 4.2, rank: 2 });
    for (const d of this.model!.districts.values()) {
      const { w, d: dp } = padSize(d);
      out.push({ key: `district:${d.id}`, x: d.x, z: d.z, r: Math.max(w, dp) / 2, rank: 1 });
    }
    const p = this.layout!.places;
    out.push({ key: 'place:door', x: p.owner.x, z: p.owner.z, r: 9, rank: 1 }, { key: 'place:hall', x: p.hall.x, z: p.hall.z, r: 6, rank: 1 }, { key: 'place:memory', x: 0, z: p.memory.z, r: 12, rank: 1 });
    return out;
  }

  /** What is under the pointer, if anything. */
  pickAt(clientX: number, clientY: number): Target | null {
    const hit = this.ground(clientX, clientY);
    const p = hit && this.grid?.at(hit.x, hit.z);
    if (!p) return null;
    const [kind, id] = [p.key.slice(0, p.key.indexOf(':')), p.key.slice(p.key.indexOf(':') + 1)];
    return { kind, id } as Target;
  }

  private ground(clientX: number, clientY: number): THREE.Vector3 | null {
    const r = this.renderer.domElement.getBoundingClientRect();
    const ray = new THREE.Raycaster();
    ray.setFromCamera(new THREE.Vector2(((clientX - r.left) / r.width) * 2 - 1, -((clientY - r.top) / r.height) * 2 + 1), this.camera);
    return ray.ray.intersectPlane(PLANE, new THREE.Vector3());
  }

  private bindPointer() {
    const el = this.renderer.domElement;
    let down: { x: number; y: number; target: Target | null } | null = null;
    el.addEventListener('pointerdown', (e) => {
      down = { x: e.clientX, y: e.clientY, target: this.pickAt(e.clientX, e.clientY) };
      const t = down.target;
      // a session's home can be carried to another lot of its street, up close
      if (t?.kind === 'resident' && this.view.kind !== 'city') {
        const r = this.model?.residents.get(t.id);
        if (r?.kind === 'session' && r.lot) {
          const d = this.model!.districts.get(r.district);
          if (d) {
            this.carry = { id: r.id, district: d.id, lot: nearestLot(lotsOf(d), r.lot.x, r.lot.z) };
            this.controls.enabled = false;
            el.setPointerCapture(e.pointerId);
            this.placeGhost();
            this.opts.onCarry(true);
          }
        }
      }
    });
    el.addEventListener('pointermove', (e) => {
      if (!this.carry || !this.model) return;
      const g = this.ground(e.clientX, e.clientY);
      const d = this.model.districts.get(this.carry.district);
      if (!g || !d) return;
      const lot = nearestLot(lotsOf(d), g.x, g.z);
      if (lot !== this.carry.lot) {
        this.carry.lot = lot;
        this.dirty = true;
      }
      this.placeGhost();
    });
    el.addEventListener('pointerup', (e) => {
      if (this.carry) return this.endCarry(true);
      if (down && Math.hypot(e.clientX - down.x, e.clientY - down.y) < 5 && down.target) this.opts.onPick(down.target);
      down = null;
    });
    el.addEventListener('pointercancel', () => this.cancelCarry());
    window.addEventListener('blur', this.onBlur);
  }

  private readonly onBlur = () => this.cancelCarry();

  private placeGhost() {
    const c = this.carry;
    const d = c && this.model?.districts.get(c.district);
    const to = d && lotsOf(d)[c!.lot];
    this.ghost.visible = !!to;
    if (to) this.ghost.position.set(to.x, 0.14, to.z - 0.2);
    this.dirty = true;
  }

  /** Ends a drag: dropped on a lot (pin there), or let go of. */
  private endCarry(drop: boolean) {
    const c = this.carry;
    this.carry = null;
    this.controls.enabled = true;
    this.ghost.visible = false;
    this.dirty = true;
    if (!c) return;
    this.opts.onCarry(false);
    const r = this.model?.residents.get(c.id);
    const d = this.model?.districts.get(c.district);
    if (!drop || !r?.lot || !d) return;
    const to = lotsOf(d)[c.lot];
    if (to && Math.hypot(to.x - r.lot.x, to.z - r.lot.z) > 1) this.opts.onDrop(c.id, d.id, to.x, to.z);
  }

  cancelCarry() {
    if (this.carry) this.endCarry(false);
  }

  get carrying() {
    return !!this.carry;
  }

  get camDistance() {
    return this.camera.position.distanceTo(this.controls.target);
  }

  /** Flies the camera to `view` (jumps under reduced motion or when `now`). */
  go(view: View, now = false) {
    this.view = view;
    const [target, dist, polar, az] = this.frame(view);
    const off = new THREE.Vector3().setFromSphericalCoords(dist, polar, az);
    const p1 = target.clone().add(off);
    if (now || this.opts.reduced) {
      this.camera.position.copy(p1);
      this.controls.target.copy(target);
      this.controls.update();
      this.fly = null;
    } else this.fly = { p0: this.camera.position.clone(), t0: this.controls.target.clone(), p1, t1: target, u: 0 };
    this.dirty = true;
  }

  private frame(view: View): [THREE.Vector3, number, number, number] {
    const lay = this.layout!;
    const aspect = Math.max(0.5, this.camera.aspect);
    if (view.kind === 'district') {
      const d = this.model?.districts.get(view.id);
      if (d) return [new THREE.Vector3(d.x, 0, d.z - 1.5), Math.max(46, padSize(d).w * 1.5) / Math.min(1, aspect / 1.4), 0.9, 0.34];
    }
    if (view.kind === 'home') {
      const r = this.model?.residents.get(view.id);
      const lot = r?.lot ?? (r?.parent ? this.model?.residents.get(r.parent)?.lot : undefined);
      if (lot) return [new THREE.Vector3(lot.x, 1.0, lot.z + 1.2), 30, 1.08, 0.3];
    }
    // the designer's city view fits a 126 x 94 m island at 196 m; a bigger town backs off in step
    const grow = Math.max(lay.halfW / 63, lay.halfD / 47, 1.6 / aspect);
    return [new THREE.Vector3(0, -2, islandCentreZ(lay) - 1), 196 * grow, 0.86, 0.3];
  }

  private fitSun() {
    const lay = this.layout!;
    const s = this.sun.shadow.camera;
    const r = Math.max(lay.halfW, lay.halfD) + 10;
    Object.assign(s, { left: -r, right: r, top: r, bottom: -r, near: 10, far: 900 });
    s.updateProjectionMatrix();
  }

  setLook(night: boolean, reduced: boolean) {
    this.opts = { ...this.opts, night, reduced };
    this.controls.enableDamping = !reduced;
    const k = this.kit;
    const lay = this.layout;
    const cz = lay ? islandCentreZ(lay) : 0;
    if (night) {
      this.sun.color.set('#9DB4FF');
      this.sun.intensity = 0.42;
      this.sun.position.set(-60, 90, cz + 50);
      this.hemi.color.set('#3C5282');
      this.hemi.groundColor.set('#141A26');
      this.hemi.intensity = 0.4;
      this.renderer.toneMappingExposure = 1.05;
      this.scene.fog!.color.set('#0E1424');
      this.scene.environmentIntensity = 0.18;
    } else {
      // mid-morning sun, as in the designer's town
      this.sun.color.set('#FFF3E0');
      this.sun.intensity = 3.1;
      this.sun.position.set(-50, 110, cz + 70);
      this.hemi.color.set('#CFE8FF');
      this.hemi.groundColor.set('#93B373');
      this.hemi.intensity = 0.7;
      this.renderer.toneMappingExposure = 1.0;
      this.scene.fog!.color.set('#E8F3F6');
      this.scene.environmentIntensity = 0.3;
    }
    this.sun.target.position.set(0, 0, cz);
    k.M.tower.map = night ? k.T.towerNight : k.T.towerDay;
    k.M.tower.needsUpdate = true;
    k.M.bulb.emissiveIntensity = night ? 2.2 : 0;
    k.M.water.color.set(night ? '#1C3456' : '#6FC1D6');
    k.M.foam.opacity = night ? 0.18 : 0.55;
    if (this.world) this.world.pools.visible = night;
    if (this.spec) this.homes.sync(this.spec.homes, night);
    this.renderer.shadowMap.needsUpdate = true;
    this.dirty = true;
  }

  get night() {
    return this.opts.night;
  }

  resize() {
    const w = this.host.clientWidth || 800,
      h = this.host.clientHeight || 600;
    this.renderer.setSize(w, h);
    this.labels.setSize(w, h);
    this.camera.aspect = w / h;
    this.camera.updateProjectionMatrix();
    this.dirty = true;
  }

  invalidate() {
    this.dirty = true;
  }

  /** One tick of the loop at `now` ms: draws only when something changed or moves. Returns whether it drew. */
  tick(now: number): boolean {
    const dt = Math.min(0.05, (now - (this.last || now)) / 1000);
    this.last = now;
    let moving = false;
    if (this.fly) {
      const f = this.fly;
      f.u = Math.min(1, f.u + dt / FLY_SECS);
      const e = f.u < 0.5 ? 4 * f.u ** 3 : 1 - (-2 * f.u + 2) ** 3 / 2;
      this.camera.position.lerpVectors(f.p0, f.p1, e);
      this.controls.target.lerpVectors(f.t0, f.t1, e);
      if (f.u >= 1) this.fly = null;
      moving = true;
    }
    if (this.controls.update()) moving = true;
    // rain falls while it is close enough to see
    const raining = this.weather.raining && this.camDistance < FAR_M;
    const ambient = (this.full.size > 0 || raining) && !this.opts.reduced && now - this.lastAmbient >= AMBIENT_MS;
    if (!this.dirty && !moving && !ambient) return false;
    if (ambient) {
      this.lastAmbient = now;
      this.t += AMBIENT_MS / 1000;
      for (const f of this.full.values()) this.pose(f, this.t);
      if (raining) this.weather.step(AMBIENT_MS / 1000);
    }
    // a camera move can change tiers: recompute the scene when it settles a little
    if (moving || this.dirty) this.maybeRetier();
    this.weather.setDistance(this.camDistance);
    // labels are decluttered when the camera rests, and every few frames while it moves
    this.render(!moving || ++this.movingFrames % 6 === 0);
    if (!moving && this.wasMoving) this.dirty = true;
    this.wasMoving = moving;
    return true;
  }

  private retierAt = new THREE.Vector3(Infinity, 0, 0);

  private maybeRetier() {
    if (this.camera.position.distanceTo(this.retierAt) < 2) return;
    this.retierAt.copy(this.camera.position);
    this.refresh();
  }

  private movingFrames = 0;
  private wasMoving = false;

  render(declutter = true) {
    this.dirty = false;
    this.renderer.render(this.scene, this.camera);
    this.labels.render(this.scene, this.camera);
    if (declutter) this.words.declutter(this.camDistance);
    this.drawn++;
  }

  /** Draw calls in the last frame. */
  get calls() {
    return this.renderer.info.render.calls;
  }

  /** Triangles in the last frame. */
  get triangles() {
    return this.renderer.info.render.triangles;
  }

  get fullCount() {
    return this.full.size;
  }

  get spec_() {
    return this.spec;
  }

  dispose() {
    window.removeEventListener('blur', this.onBlur);
    for (const f of this.full.values()) this.dropFull(f);
    this.full.clear();
    if (this.world) disposeWorld(this.world);
    this.homes.dispose();
    this.weather.dispose();
    this.figures.dispose();
    this.words.dispose();
    this.cache.dispose();
    disposeKit(this.rigKit);
    disposeTownKit(this.kit);
    this.ghost.geometry.dispose();
    (this.ghost.material as THREE.Material).dispose();
    this.env.dispose();
    this.pmrem.dispose();
    this.controls.dispose();
    this.renderer.dispose();
    this.renderer.domElement.remove();
    this.labels.domElement.remove();
  }
}

