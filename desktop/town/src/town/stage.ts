// The town on screen: one three.js renderer over the static world, the homes, the instanced district figures
// and up to 24 full characters, with DOM labels on top. It draws on demand, at three speeds: 60 fps while the
// camera or a carried home moves, 30 fps for gentle life (typing, rain, the selection ring) for 20 s after the last
// input while the window has focus, and nothing at all at rest: not even an animation frame is asked for.
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { CSS2DRenderer } from 'three/addons/renderers/CSS2DRenderer.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { phaseOf } from './clock';
import { Labels, type Target } from './labels';
import { walkSecs } from './poses';
import { LOT_W, PAD_D, islandCentreZ, layoutOf, lotsOf, nearestLot, padSize, towerAt, type TownLayout } from './layout';
import { LOOKS, type LookHomes, type LookInstance, type LookName, type LookPeople, type LookWeather, type LookWorld } from './look';
import type { TownModel } from './model';
import type { DistrictView } from './types';
import { PickGrid, standingAt, type Pickable } from './pick';
import { autoTier, Pipeline, TIERS, type TierName } from './pipeline';
import { diff, FAR_M, specOf, type Lod, type SceneSpec } from './spec';

export type PlaceId = 'door' | 'hall' | 'everyone' | 'ideas' | 'yard' | 'memory' | 'disk';
export type View = { kind: 'city' } | { kind: 'district'; id: string } | { kind: 'home'; id: string } | { kind: 'place'; id: PlaceId };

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
  /** How the town is drawn; blocks by default. */
  look?: LookName;
  /** The quality tier, or `auto` to pick one from the first frames. */
  tier?: TierChoice;
  ambient?: Ambient;
  /** The hour of the day, local time: where the sun is. */
  hour?: number;
  power?: Power;
  /** The town picked a tier for this Mac. */
  onTier?: (picked: TierName) => void;
  /** A town built again after it let go of its context: where the camera was and the tier it had picked. */
  resume?: Resume;
  /** The device's time, epoch ms: a quiet street's "last worked 2 d ago". */
  now?: () => number;
  /** The camera came to rest: the bar names where it looks. */
  onSettle?: () => void;
}

/** What a town hands to the one built after it: the camera, and the tier picked from the first frames. */
export interface Resume {
  view: View;
  at: [number, number, number];
  target: [number, number, number];
  tier: TierName | null;
}

export type TierChoice = TierName | 'auto';
/** What a held key does to the camera: move over the ground, turn round where it looks, or zoom. */
export type CameraKey = 'up' | 'down' | 'left' | 'right' | 'turnLeft' | 'turnRight' | 'in' | 'out';
/** Gentle life runs while the owner is here (`attended`), always, or never. */
export type Ambient = 'attended' | 'always' | 'off';
export interface Power {
  battery: boolean;
  lowPower: boolean;
}

/** Ambient motion (typing, breathing, rain) runs at this rate, and only while it is on screen. */
export const AMBIENT_MS = 1000 / 30;
/** Motion draws at most at 60 fps, on a 120 Hz display too. */
export const ACTIVE_MS = 1000 / 60;
/** Gentle life settles this long after the last input. */
export const ATTEND_MS = 20_000;
/** A Retina screen draws at 1.5 device pixels per point, not 2: the town stays sharp at half the fill. */
export const MAX_DPR = TIERS.high.dpr;
/** Camera moves: a spring without bounce, like the app's panels. */
const RETIER_SHARE = 0.04;
const FLY_SECS = 0.85;
/** Keys move the camera this many camera-distances a second, so a step feels the same near and far. */
const KEY_PAN = 0.85;
/** Q and E turn the town this fast, radians a second; - and = zoom by this factor a second. */
const KEY_TURN = 1.4;
const KEY_ZOOM = 1.6;
/** A double click flies this much closer, never nearer than the street. */
const DOUBLE_ZOOM = 0.55;
const NEAR_FLY_M = 16;
/** A press that moves this far is a drag, not a click. */
const DRAG_PX = 5;
/** Past this distance the bar says Town; under the other, a home the camera is over. */
/** The town's usual angle: from the south, a little east; and the turns a long street or a narrow canvas may use. */
const FRONT_AZ = 0.3;
const TURNS = [-0.3, 0.6, -0.6, 0.9, -0.9, 1.2, -1.2];
const HOME_M = 30,
  HOME_POLAR = 1.08;
const STREET_POLAR = 0.95,
  CITY_POLAR = 0.86,
  MAX_DIST_M = 420;
const WHERE_TOWN_M = 150,
  WHERE_HOME_M = 46;
/** A walker stays this long at the other's place to talk, then goes back. */
export const VISIT_MS = 6_000;
/** Closer than this, two residents share a home: no walk to talk. */
const VISIT_NEAR_M = 9;
/** Night and day ease into each other over this long. */
const LIGHT_SECS = 1.2;
/** The shadow covers this much around the street and the home. */
const NEAR_SHADOW_M = 38;

const PLANE = new THREE.Plane(new THREE.Vector3(0, 1, 0), 0);

export class TownStage {
  private readonly pipe: Pipeline;
  readonly labels = new CSS2DRenderer();
  readonly scene = new THREE.Scene();
  readonly camera = new THREE.PerspectiveCamera(26, 1, 1, 2000);
  readonly controls: OrbitControls;
  private look!: LookInstance;
  private env: THREE.WebGLRenderTarget | null = null;
  private sun = new THREE.DirectionalLight('#FFF1DC', 2.6);
  private hemi = new THREE.HemisphereLight('#CFE8FF', '#9CB77A', 1.0);
  private world: LookWorld | null = null;
  private worldKey = '';
  private homes!: LookHomes;
  private people!: LookPeople;
  private words: Labels;
  private weather!: LookWeather;
  private tiers = new Map<string, Lod>();
  private spec: SceneSpec | null = null;
  private grid: PickGrid | null = null;
  layout: TownLayout | null = null;
  private model: TownModel | null = null;
  private dirty = true;
  /** The controls moved the camera since the last tick. */
  private cameraMoved = false;
  private fly: { t0: THREE.Vector3; t1: THREE.Vector3; s0: THREE.Spherical; s1: THREE.Spherical; dTheta: number; k: number } | null = null;
  private last = 0;
  private lastAmbient = 0;
  private t = 0;
  private picked: string | null = null;
  private raf = 0;
  private paused = false;
  private lost = false;
  private attendUntil = 0;
  private focused = document.hasFocus?.() ?? true;
  private lookMoving = false;
  private hour: number;
  private power: Power;
  private tierChoice: TierChoice;
  /** The tier the town picked from its first frames, shown in the settings. */
  tierPicked: TierName | null = null;
  private probe: number[] | null = null;
  private lastDrawAt = 0;
  ambient: Ambient;
  /** How long gentle life runs after the last input. */
  attendMs = ATTEND_MS;
  view: View = { kind: 'city' };
  private carry: { id: string; district: string; lot: number } | null = null;
  /** Where a carried home would land: a lit pad on that lot. */
  private ghost = new THREE.Mesh(new THREE.PlaneGeometry(9.4, 13.4).rotateX(-Math.PI / 2), new THREE.MeshBasicMaterial({ color: '#0A84FF', transparent: true, opacity: 0.32, depthWrite: false, toneMapped: false }));
  /** Frames drawn, and whole worlds built, for tests. */
  drawn = 0;
  worldBuilds = 0;
  /** Shaders compiled ahead of the first frames, once per look. */
  compiled: Promise<void> = Promise.resolve();

  constructor(
    private readonly host: HTMLElement,
    private opts: StageOptions,
    private readonly capacity = 512,
  ) {
    this.hour = opts.hour ?? 10.5;
    this.power = opts.power ?? { battery: false, lowPower: false };
    this.tierChoice = opts.tier ?? 'auto';
    this.tierPicked = opts.resume?.tier ?? null;
    this.ambient = opts.ambient ?? 'attended';
    this.pipe = new Pipeline(host, !!opts.capture);
    this.labels.domElement.className = 'town-labels';
    host.appendChild(this.labels.domElement);
    this.scene.add(this.sun, this.sun.target, this.hemi);
    this.pipe.useSun(this.sun);
    this.pipe.setTier(this.startTier());
    this.words = new Labels((t) => opts.onPick(t), opts.now ?? Date.now);
    this.ghost.visible = false;
    this.ghost.renderOrder = 2;
    this.scene.add(this.words.root, this.ghost);
    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.enableDamping = !opts.reduced;
    this.controls.dampingFactor = 0.08;
    this.controls.minPolarAngle = 0.3;
    this.controls.maxPolarAngle = 1.25;
    this.controls.minDistance = 6;
    this.controls.maxDistance = MAX_DIST_M;
    // like a map or a block game: drag moves over the ground, right drag (or Option drag) turns, scroll zooms to the
    // pointer; a pinch zooms and two fingers turn
    this.controls.screenSpacePanning = false;
    this.controls.mouseButtons = { LEFT: THREE.MOUSE.PAN, MIDDLE: THREE.MOUSE.DOLLY, RIGHT: THREE.MOUSE.ROTATE };
    this.controls.touches = { ONE: THREE.TOUCH.PAN, TWO: THREE.TOUCH.DOLLY_ROTATE };
    this.controls.zoomToCursor = true;
    this.controls.panSpeed = 1;
    // a camera change is motion, held to the motion frame rate, not a change to what is drawn
    this.controls.addEventListener('change', () => {
      this.keepInBounds();
      this.cameraMoved = true;
      this.wake();
    });
    this.controls.addEventListener('start', () => {
      this.fly = null;
      this.chosen = null;
    });
    this.controls.addEventListener('end', () => this.settled());
    this.bindPointer();
    this.bindLife();
    this.useLook(opts.look ?? 'blocks');
    this.resize();
  }

  /** The camera and the picked tier, for a town built again later. */
  keep(): Resume {
    const { x, y, z } = this.camera.position,
      t = this.controls.target;
    return { view: this.view, at: [x, y, z], target: [t.x, t.y, t.z], tier: this.tierPicked };
  }

  get renderer(): THREE.WebGLRenderer {
    return this.pipe.renderer;
  }

  get lookName(): LookName {
    return this.look.name;
  }

  /** Draws the town in `name`'s look: the old look's meshes are freed and the town is built again. */
  useLook(name: LookName, force = false) {
    if (this.look?.name === name && !force) return;
    if (this.look && !this.dropped) this.dropLook();
    this.dropped = false;
    this.look = LOOKS[name]();
    this.look.redraw = () => this.invalidate();
    const r = this.look.render;
    this.renderer.toneMapping = r.toneMapping;
    this.renderer.shadowMap.type = r.shadowType;
    // the environment is made for a look that wants it and freed with its generator for one that doesn't
    if (r.env && !this.env) {
      const pmrem = new THREE.PMREMGenerator(this.renderer);
      const room = new RoomEnvironment();
      this.env = pmrem.fromScene(room, 0.04);
      room.dispose();
      pmrem.dispose();
    } else if (!r.env && this.env) {
      this.env.dispose();
      this.env = null;
    }
    this.scene.environment = r.env ? this.env!.texture : null;
    this.scene.fog = r.fog ? new THREE.Fog('#E8F3F6', ...r.fog) : null;
    this.homes = this.look.homes(128);
    this.people = this.look.people(this.capacity);
    this.weather = this.look.weather();
    this.scene.add(this.weather.group, this.homes.group, this.people.group, this.look.extras);
    this.look.tier(this.pipe.tier);
    this.look.select(this.picked);
    this.worldKey = '';
    this.tiers.clear();
    if (this.host.clientWidth) this.resize();
    if (this.model) this.setModel(this.model);
  }

  /** Whether the look was let go with a lost context and waits to be built again. */
  private dropped = false;

  private dropLook() {
    if (this.world) {
      this.look.disposeWorld(this.world);
      this.world.group.removeFromParent();
      this.world = null;
    }
    for (const g of [this.homes.group, this.people.group, this.weather.group, this.look.extras]) g.removeFromParent();
    this.homes.dispose();
    this.people.dispose();
    this.weather.dispose();
    this.look.dispose();
  }

  /** Brings the scene to `model`. */
  setModel(model: TownModel) {
    this.model = model;
    // a lost context builds nothing; the town is built from the last model when it comes back
    if (this.lost) return;
    const districts = [...model.districts.values()];
    const homesAt = [...model.residents.values()].filter((r) => r.kind === 'session' && r.lot);
    const plaques = [...model.plaques.values()];
    const key = this.look.worldKey(districts, plaques, homesAt, model.summary);
    if (key !== this.worldKey) {
      if (this.world) {
        this.world.group.removeFromParent();
        this.look.disposeWorld(this.world);
      }
      this.layout = layoutOf(districts);
      this.worldBuilds++;
      this.world = this.look.world(this.layout, districts, plaques, homesAt, model.summary);
      this.scene.add(this.world.group);
      const first = !this.worldKey;
      this.worldKey = key;
      this.weather.sync(model, this.layout);
      // a new world takes the light (and its night swaps), then the look readies it before its first frame
      this.relight(0);
      this.look.prepare(this.world);
      if (first) this.open();
      this.world.show(model.summary, districts, plaques);
      this.refresh();
      this.invalidate();
      if (first) this.compile();
      return;
    }
    // a count changed: only its part is built again, and the shadows draw once
    const shown = this.world!.show(model.summary, districts, plaques);
    if (shown === 'shape') this.pipe.invalidateShadow();
    const storm = this.weather.storm;
    this.weather.sync(model, this.layout!);
    if (storm !== this.weather.storm) this.relight(LIGHT_SECS);
    // a delta that changes nothing drawn (the clock, the figures in the bars) draws no frame
    if (this.refresh() || shown || storm !== this.weather.storm) this.invalidate();
  }

  /** The first view: an ease in from a little further out, whose frames tell the town how this Mac copes. */
  private open() {
    const r = this.opts.resume;
    if (r) {
      // built again: the camera where it was, with no ease in and no new tier pick
      this.view = r.view;
      this.camera.position.set(...r.at);
      this.controls.target.set(...r.target);
      this.controls.update();
      this.settled();
      return;
    }
    this.go(this.view, true);
    if (this.opts.reduced || this.tierChoice !== 'auto') return;
    const [target, dist, polar, az] = this.frame(this.view);
    this.camera.position.copy(target).add(new THREE.Vector3().setFromSphericalCoords(dist * 1.35, polar - 0.08, az - 0.35));
    this.controls.target.copy(target);
    this.go(this.view);
    this.probe = [];
  }

  /** The tier to start in: the owner's choice, else Balanced (Low in Low Power Mode) until the first frames. */
  private startTier(): TierName {
    if (this.tierChoice !== 'auto') return this.tierChoice;
    if (this.tierPicked) return this.tierPicked;
    return this.power.lowPower ? 'low' : 'balanced';
  }

  /** Compiles every shader the look can draw, hidden ones too (night, rain), so no frame stalls on one later. */
  private compile() {
    const warm = this.look.warmup();
    warm.position.set(0, -50, 0);
    this.scene.add(warm);
    const hidden: THREE.Object3D[] = [];
    this.scene.traverse((o) => {
      if (!o.visible) {
        hidden.push(o);
        o.visible = true;
      }
    });
    // three.js collects the programs synchronously, then waits for the driver
    this.compiled = this.renderer.compileAsync(this.scene, this.camera).then(
      () => {},
      () => {},
    );
    for (const o of hidden) o.visible = false;
    warm.removeFromParent();
    (warm.userData.dispose as (() => void) | undefined)?.();
  }

  /** Recomputes the scene from the model and the camera, and applies what changed. */
  /** Brings the scene to the model; true when something drawn changed (the caller asks for the frame). */
  private refresh(): boolean {
    if (!this.model || !this.layout) return false;
    const cam = this.camera.position;
    const was = this.spec;
    this.spec = specOf(this.model, { cam: { x: cam.x, y: cam.y, z: cam.z }, selected: this.selected, tiers: this.tiers, visits: this.visits });
    const spec = this.spec;
    const moved = !was || [diff(was.residents, spec.residents), diff(was.homes, spec.homes), diff(was.blocks, spec.blocks)].some((p) => p.add.length || p.update.length || p.remove.length);
    for (const n of spec.residents.values()) this.tiers.set(n.key, n.lod);
    for (const k of this.tiers.keys()) if (!spec.residents.has(k)) this.tiers.delete(k);
    if (this.homes.sync(spec.homes, this.opts.night)) this.pipe.invalidateShadow();
    this.people.sync(spec.residents.values(), this.opts.reduced);
    this.walking = !!this.people.step && !this.opts.reduced && this.people.walking === true;
    this.words.sync(this.model, spec, this.layout.places, this.camDistance);
    // built on the first pick after a change: a moving camera with no pointer never needs it
    if (moved) this.grid = null;
    return moved;
  }

  get selected(): string | null {
    return this.picked;
  }

  /** The selected resident: its outline and ring, and the tiers around it. */
  set selected(id: string | null) {
    this.picked = id;
    if (this.look.select(id)) this.invalidate();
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

  /** What is under the pointer, if anything: a resident's body or a house where the pointer meets it, standing up
   *  from the ground, else what the ground there belongs to. */
  pickAt(clientX: number, clientY: number): Target | null {
    const ray = this.rayAt(clientX, clientY);
    const stood = this.spec && standingAt(ray, this.spec);
    if (stood) return { kind: 'resident', id: stood };
    const hit = ray.intersectPlane(PLANE, new THREE.Vector3());
    if (hit && !this.grid && this.spec) this.grid = new PickGrid(this.pickables(this.spec));
    const p = hit && this.grid?.at(hit.x, hit.z);
    if (!p) return null;
    const [kind, id] = [p.key.slice(0, p.key.indexOf(':')), p.key.slice(p.key.indexOf(':') + 1)];
    return { kind, id } as Target;
  }

  private rayAt(clientX: number, clientY: number): THREE.Ray {
    const r = this.renderer.domElement.getBoundingClientRect();
    const ray = new THREE.Raycaster();
    ray.setFromCamera(new THREE.Vector2(((clientX - r.left) / r.width) * 2 - 1, -((clientY - r.top) / r.height) * 2 + 1), this.camera);
    return ray.ray;
  }

  private ground(clientX: number, clientY: number): THREE.Vector3 | null {
    return this.rayAt(clientX, clientY).intersectPlane(PLANE, new THREE.Vector3());
  }

  private bindPointer() {
    const el = this.renderer.domElement;
    // Option drag turns the town: the controls read the button map when the drag starts, so it is set first
    window.addEventListener('pointerdown', this.onOptionDrag, true);
    // a drag that starts on a label moves the camera like one on the ground; a click on it still picks it. The
    // moves are read on the window, so a quick flick that leaves the tag still pans
    let onLabel: PointerEvent | null = null;
    const labelMove = (e: PointerEvent) => {
      if (!onLabel || !e.buttons || this.lent) return labelDone();
      if (Math.hypot(e.clientX - onLabel.clientX, e.clientY - onLabel.clientY) < DRAG_PX) return;
      const from = onLabel;
      labelDone();
      el.dispatchEvent(new PointerEvent('pointerdown', from));
    };
    const labelDone = () => {
      onLabel = null;
      window.removeEventListener('pointermove', labelMove, true);
      window.removeEventListener('pointerup', labelDone, true);
    };
    this.labels.domElement.addEventListener('pointerdown', (e) => {
      if (!e.isPrimary) return;
      onLabel = e;
      window.addEventListener('pointermove', labelMove, true);
      window.addEventListener('pointerup', labelDone, true);
    });
    // the wheel over a label zooms like it does over the ground
    this.labels.domElement.addEventListener(
      'wheel',
      (e) => {
        e.preventDefault();
        el.dispatchEvent(new WheelEvent('wheel', e));
      },
      { passive: false },
    );
    // a trackpad pinch: WebKit sends gesture events for it, with the scale since the pinch began
    let pinched = 1;
    const inTown = (e: Event) => e.target instanceof Node && !!el.parentElement?.contains(e.target);
    window.addEventListener('gesturestart', (e) => {
      if (!inTown(e)) return;
      e.preventDefault();
      pinched = 1;
    });
    window.addEventListener('gesturechange', (e) => {
      const scale = (e as unknown as { scale?: number }).scale;
      if (!inTown(e) || this.lent || !scale) return;
      e.preventDefault();
      this.zoomBy(pinched / scale);
      pinched = scale;
    });
    window.addEventListener('gestureend', (e) => inTown(e) && this.settled());
    el.addEventListener('dblclick', (e) => {
      if (this.lent || this.carry) return;
      const g = this.ground(e.clientX, e.clientY);
      if (g) this.flyTo(g);
    });
    el.addEventListener('contextmenu', (e) => e.preventDefault());
    let down: { x: number; y: number; target: Target | null } | null = null;
    // a plain left press on a session's home, up close, may become a carry once it moves DRAG_PX; a click still picks
    let held: { id: string; district: string; lot: number; pointer: number } | null = null;
    el.addEventListener('pointerdown', (e) => {
      if (this.lent) return;
      down = { x: e.clientX, y: e.clientY, target: this.pickAt(e.clientX, e.clientY) };
      held = null;
      const t = down.target;
      const plain = e.button === 0 && !e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey;
      if (plain && t?.kind === 'resident' && this.where().kind !== 'city') {
        const r = this.model?.residents.get(t.id);
        const d = r?.kind === 'session' && r.lot ? this.model!.districts.get(r.district) : undefined;
        if (r?.lot && d) {
          held = { id: r.id, district: d.id, lot: nearestLot(lotsOf(d), r.lot.x, r.lot.z), pointer: e.pointerId };
          // the press belongs to the home, not to a pan of the ground
          this.controls.enabled = false;
        }
      }
    });
    el.addEventListener('pointermove', (e) => {
      if (this.lent) return;
      if (held && down && e.buttons & 1 && Math.hypot(e.clientX - down.x, e.clientY - down.y) >= DRAG_PX) {
        const { pointer, ...c } = held;
        held = null;
        this.carry = c;
        el.setPointerCapture(pointer);
        this.placeGhost();
        this.opts.onCarry(true);
      }
      if (!this.carry) return this.hoverSoon(e.clientX, e.clientY);
      if (!this.model) return;
      const g = this.ground(e.clientX, e.clientY);
      const d = this.model.districts.get(this.carry.district);
      if (!g || !d) return;
      const lot = nearestLot(lotsOf(d), g.x, g.z);
      if (lot !== this.carry.lot) {
        this.carry.lot = lot;
        this.invalidate();
      }
      this.placeGhost();
    });
    el.addEventListener('pointerup', (e) => {
      if (this.lent) return;
      if (held) {
        held = null;
        this.controls.enabled = true;
      }
      if (this.carry) return this.endCarry(true);
      if (down && Math.hypot(e.clientX - down.x, e.clientY - down.y) < DRAG_PX && down.target) this.opts.onPick(down.target);
      down = null;
    });
    el.addEventListener('pointercancel', () => {
      held = null;
      this.controls.enabled = true;
      this.cancelCarry();
    });
    el.addEventListener('pointerleave', () => this.hoverOn(null));
    window.addEventListener('blur', this.onBlur);
    // the context can be lost (the GPU process restarts): the world is built again, not re-uploaded, because the
    // static chunks dropped their CPU copies
    el.addEventListener('webglcontextlost', this.onLost);
    el.addEventListener('webglcontextrestored', this.onRestored);
  }

  private readonly onOptionDrag = (e: PointerEvent) => {
    if (e.target !== this.renderer.domElement) return;
    this.controls.mouseButtons.LEFT = e.altKey ? THREE.MOUSE.ROTATE : THREE.MOUSE.PAN;
  };

  /** Someone walks to a new spot: frames run until all arrive. */
  private walking = false;

  /** Keys held down that move the camera, by direction. */
  private held = new Set<CameraKey>();

  /** A camera key went down or up: the camera moves every frame while one is held. */
  hold(key: CameraKey, down: boolean) {
    if (down) {
      if (this.held.has(key)) return;
      this.held.add(key);
      this.fly = null;
      this.chosen = null;
      this.attend();
    } else if (this.held.delete(key) && !this.held.size) this.settled();
    this.wake();
  }

  /** Lets go of every held key: the window lost focus, or a field took it. */
  releaseKeys() {
    if (!this.held.size) return;
    this.held.clear();
    this.settled();
  }

  get keysHeld() {
    return this.held.size > 0;
  }

  /** One step of the keys: move over the ground facing the camera's way, turn round the target, zoom. */
  private stepKeys(dt: number) {
    const h = this.held;
    const fwd = new THREE.Vector3().subVectors(this.controls.target, this.camera.position).setY(0).normalize();
    const right = new THREE.Vector3(-fwd.z, 0, fwd.x);
    const move = new THREE.Vector3();
    if (h.has('up')) move.add(fwd);
    if (h.has('down')) move.sub(fwd);
    if (h.has('right')) move.add(right);
    if (h.has('left')) move.sub(right);
    if (move.lengthSq()) {
      move.normalize().multiplyScalar(KEY_PAN * this.camDistance * dt);
      this.controls.target.add(move);
      this.camera.position.add(move);
    }
    const turn = (h.has('turnLeft') ? 1 : 0) - (h.has('turnRight') ? 1 : 0);
    const zoom = (h.has('out') ? 1 : 0) - (h.has('in') ? 1 : 0);
    if (turn || zoom) {
      const off = new THREE.Spherical().setFromVector3(this.camera.position.clone().sub(this.controls.target));
      off.theta += turn * KEY_TURN * dt;
      off.radius = THREE.MathUtils.clamp(off.radius * Math.exp(zoom * Math.log(KEY_ZOOM) * dt), this.controls.minDistance, this.controls.maxDistance);
      this.camera.position.copy(this.controls.target).add(new THREE.Vector3().setFromSpherical(off));
    }
    this.camera.lookAt(this.controls.target);
    this.keepInBounds();
  }

  /** Moves the camera nearer (below 1) or farther (above 1) from what it looks at, within the zoom limits. */
  zoomBy(f: number) {
    const off = this.camera.position.clone().sub(this.controls.target);
    const len = THREE.MathUtils.clamp(off.length() * f, this.controls.minDistance, this.controls.maxDistance);
    this.camera.position.copy(this.controls.target).add(off.setLength(len));
    this.fly = null;
    this.chosen = null;
    this.camera.lookAt(this.controls.target);
    this.attend();
    this.wake();
  }

  /** Keeps the point the camera looks at over the island; the camera moves with it. */
  private keepInBounds() {
    const lay = this.layout;
    if (!lay) return;
    const t = this.controls.target;
    const cz = islandCentreZ(lay);
    const x = THREE.MathUtils.clamp(t.x, -lay.halfW, lay.halfW),
      z = THREE.MathUtils.clamp(t.z, cz - lay.halfD, cz + lay.halfD);
    if (x === t.x && z === t.z && t.y === 0) return;
    const d = new THREE.Vector3(x - t.x, -t.y, z - t.z);
    t.add(d);
    this.camera.position.add(d);
  }

  /** Flies to a point on the ground, a little closer: a double click. */
  flyTo(at: THREE.Vector3) {
    this.chosen = null;
    const off = new THREE.Spherical().setFromVector3(this.camera.position.clone().sub(this.controls.target));
    const dist = Math.max(NEAR_FLY_M, off.radius * DOUBLE_ZOOM);
    const target = at.clone().setY(0);
    if (this.opts.reduced) {
      this.controls.target.copy(target);
      this.camera.position.copy(target).add(new THREE.Vector3().setFromSpherical(new THREE.Spherical(dist, off.phi, off.theta)));
      this.camera.lookAt(target);
      this.keepInBounds();
      this.settled();
    } else this.fly = { t0: this.controls.target.clone(), t1: target, s0: off, s1: new THREE.Spherical(dist, off.phi, off.theta), dTheta: 0, k: 0 };
    this.invalidate();
  }

  private readonly onLost = (e: Event) => {
    e.preventDefault();
    this.lost = true;
    cancelAnimationFrame(this.raf);
    this.raf = 0;
    // let go of the look now: a lost context drops deletes silently, a restored one would warn about each
    this.dropLook();
    this.dropped = true;
    this.env?.dispose();
    this.env = null;
    this.pipe.lose();
    // frames timed across a loss say nothing about this Mac: keep the tier the town has
    this.probe = null;
  };

  private readonly onRestored = () => {
    this.lost = false;
    this.useLook(this.look.name, true);
    this.invalidate();
  };

  private readonly onBlur = () => {
    this.focused = false;
    this.cancelCarry();
    if (!this.lent) this.controls.enabled = true;
    this.releaseKeys();
  };

  private hoverAt: [number, number] | null = null;
  private hoverRaf = 0;

  /** Hover is picked at most once a display frame, however fast the pointer moves. */
  private hoverSoon(x: number, y: number) {
    this.hoverAt = [x, y];
    if (this.hoverRaf) return;
    this.hoverRaf = requestAnimationFrame(() => {
      this.hoverRaf = 0;
      const t = this.hoverAt && this.pickAt(...this.hoverAt);
      this.renderer.domElement.style.cursor = t ? 'pointer' : '';
      this.hoverOn(t?.kind === 'resident' ? t.id : null);
    });
  }

  /** The pointer cue over resident `id`, or none. */
  hoverOn(id: string | null) {
    if (this.look.hover(id)) this.invalidate();
  }

  /** Input of any kind: gentle life may run for a while. */
  private bindLife() {
    for (const ev of ['pointermove', 'pointerdown', 'wheel', 'keydown'] as const) window.addEventListener(ev, this.onInput, { passive: true });
    window.addEventListener('focus', this.onFocus);
  }

  private readonly onInput = () => this.attend();
  private readonly onFocus = () => {
    this.focused = true;
    this.attend();
  };

  /** The owner is here: gentle life runs for the next 20 s. */
  attend() {
    this.attendUntil = performance.now() + this.attendMs;
    this.wake();
  }

  private placeGhost() {
    const c = this.carry;
    const d = c && this.model?.districts.get(c.district);
    const to = d && lotsOf(d)[c!.lot];
    this.ghost.visible = !!to;
    if (to) this.ghost.position.set(to.x, 0.14, to.z - 0.2);
    this.invalidate();
  }

  /** Ends a drag: dropped on a lot (pin there), or let go of. */
  private endCarry(drop: boolean) {
    const c = this.carry;
    this.carry = null;
    this.controls.enabled = true;
    this.ghost.visible = false;
    this.invalidate();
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
    this.chosen = view;
    const [target, dist, polar, az] = this.frame(view);
    const off = new THREE.Vector3().setFromSphericalCoords(dist, polar, az);
    if (now || this.opts.reduced) {
      this.camera.position.copy(target).add(off);
      this.controls.target.copy(target);
      this.controls.update();
      this.fly = null;
      this.settled();
    } else {
      const s0 = new THREE.Spherical().setFromVector3(this.camera.position.clone().sub(this.controls.target)),
        s1 = new THREE.Spherical(dist, polar, az);
      let dTheta = s1.theta - s0.theta;
      if (dTheta > Math.PI) dTheta -= 2 * Math.PI;
      if (dTheta < -Math.PI) dTheta += 2 * Math.PI;
      this.fly = { t0: this.controls.target.clone(), t1: target, s0, s1, dTheta, k: 0 };
    }
    this.invalidate();
  }

  /** One step of a camera move: the target moves in a line, the camera swings round it with its distance on a
   *  log scale (so a zoom from the city to a desk feels even), timed as a spring without bounce. */
  private stepFly(dt: number) {
    const f = this.fly!;
    f.k = Math.min(1, f.k + dt / FLY_SECS);
    const w = 7.5 * f.k,
      e = f.k >= 1 ? 1 : (1 - (1 + w) * Math.exp(-w)) / (1 - 8.5 * Math.exp(-7.5));
    this.controls.target.lerpVectors(f.t0, f.t1, e);
    const r = Math.exp(Math.log(f.s0.radius) + (Math.log(f.s1.radius) - Math.log(f.s0.radius)) * e);
    this.camera.position.copy(this.controls.target).add(new THREE.Vector3().setFromSpherical(new THREE.Spherical(r, f.s0.phi + (f.s1.phi - f.s0.phi) * e, f.s0.theta + f.dTheta * e)));
    this.camera.lookAt(this.controls.target);
    if (f.k >= 1) {
      this.fly = null;
      this.settled();
    }
  }

  /** The camera came to rest: the shadow covers this part of town at this zoom. */
  private settled() {
    const lay = this.layout;
    if (!lay) return;
    const far = this.camDistance > 110;
    this.pipe.fitShadow(far ? new THREE.Vector3(0, 0, islandCentreZ(lay)) : this.controls.target, far ? Math.max(lay.halfW, lay.halfD) + 10 : NEAR_SHADOW_M);
    if (this.probe) this.pickTier();
    this.invalidate();
    this.opts.onSettle?.();
  }

  /** Where the camera looks, as the bar names it: a home when close over one, a street when over its lawn, else
   *  the town. It follows the camera, however it got there. */
  where(): View {
    const m = this.model;
    if (!m) return { kind: 'city' };
    // what the owner chose last is where the camera is, until the owner moves it
    const c = this.chosen;
    if (c && (c.kind === 'city' || c.kind === 'place' || (c.kind === 'district' ? m.districts.has(c.id) : m.residents.has(c.id)))) return c;
    const t = this.controls.target,
      dist = this.camDistance;
    if (dist < WHERE_HOME_M)
      for (const r of m.residents.values())
        if (r.kind === 'session' && r.lot && Math.abs(r.lot.x - t.x) < LOT_W / 2 && Math.abs(r.lot.z + 1 - t.z) < PAD_D / 2) return { kind: 'home', id: r.id };
    for (const d of m.districts.values()) {
      const { w, d: dp } = padSize(d);
      // a street is in view up to a little past the distance its own view backs off to, which a long street on a
      // narrow window makes far more than a short one
      if (Math.abs(d.x - t.x) < w / 2 + 2 && Math.abs(d.z - t.z) < dp / 2 + 2 && dist <= Math.max(WHERE_TOWN_M, this.streetFit(d)[1] * 1.25))
        return { kind: 'district', id: d.id };
    }
    return { kind: 'city' };
  }

  /** The view the owner chose last (a level, a street, a home); cleared once the owner moves the camera. */
  private chosen: View | null = null;

  /** Each street's framing at the canvas's size now: kept until the size, the card or the street changes. */
  private fits = new Map<string, [THREE.Vector3, number, number, number]>();
  private fitsKey = '';

  /** The whole street in view: its homes, its stalls, and its tower to the top of the crane. A long street on a
   *  narrow canvas is seen at an angle, along its length, when that brings it much nearer than seen from the front. */
  private streetFit(d: DistrictView): [THREE.Vector3, number, number, number] {
    const key = `${this.host.clientWidth}x${this.host.clientHeight}|${this.inset}`;
    if (key !== this.fitsKey) {
      this.fits.clear();
      this.fitsKey = key;
    }
    const { w } = padSize(d);
    const t = towerAt(d);
    const top = 1.875 + d.shipped * 0.625 + (d.review ? 6.5 : 0.5);
    const own = `${d.id}|${d.x}|${d.z}|${w}|${top}`;
    const kept = this.fits.get(own);
    if (kept) return kept;
    const box = [
      [d.x - w / 2, 0, d.z - 7.5], [d.x + w / 2, 0, d.z - 7.5], [d.x - w / 2, 0, d.z + 7], [d.x + w / 2, 0, d.z + 7],
      [t.x - 3, top, t.z - 3], [t.x + 3, top, t.z + 3],
    ].map(([x, y, z]) => new THREE.Vector3(x, y, z));
    const at = new THREE.Vector3(d.x, Math.min(top, 12) / 3, d.z - 0.5);
    const [dist, az] = this.bestFit(at, box, STREET_POLAR);
    const fit: [THREE.Vector3, number, number, number] = [at, dist, STREET_POLAR, az];
    this.fits.set(own, fit);
    return fit;
  }

  /** The nearest framing of `points` from the town's usual angle, or from a turn that brings them a fifth nearer. */
  private bestFit(at: THREE.Vector3, points: THREE.Vector3[], polar: number): [number, number] {
    const front = this.fitDistance(at, points, polar, FRONT_AZ);
    let best: [number, number] = [front, FRONT_AZ];
    for (const az of TURNS) {
      const dist = this.fitDistance(at, points, polar, az);
      if (dist < front * 0.8 && dist < best[0]) best = [dist, az];
    }
    return best;
  }

  /** The opening ease is over: its frame intervals pick the tier. */
  private pickTier() {
    const samples = this.probe!;
    this.probe = null;
    this.tierPicked = autoTier(samples, { onBattery: this.power.battery, lowPower: this.power.lowPower });
    if (this.tierChoice === 'auto') this.applyTier(this.tierPicked);
    this.opts.onTier?.(this.tierPicked);
  }

  get tier(): TierChoice {
    return this.tierChoice;
  }

  get tierName(): TierName {
    return this.pipe.tierName;
  }

  /** The owner's tier, or `auto` for the town's own pick. */
  setTier(choice: TierChoice) {
    this.tierChoice = choice;
    this.applyTier(choice === 'auto' ? this.tierPicked ?? this.startTier() : choice);
  }

  private applyTier(name: TierName) {
    if (name === this.pipe.tierName) return;
    this.pipe.setTier(name);
    this.look.tier(this.pipe.tier);
    this.resize();
  }

  /** Power changed: Low Power Mode drops an automatic tier to Low, battery takes it off High. */
  setPower(p: Power) {
    this.power = p;
    if (this.tierChoice !== 'auto') return;
    const now = this.pipe.tierName;
    if (p.lowPower) this.applyTier('low');
    else if (p.battery && now === 'high') this.applyTier('balanced');
    else if (!p.lowPower && now === 'low' && this.tierPicked !== 'low') this.applyTier(this.tierPicked ?? 'balanced');
  }

  setAmbient(mode: Ambient) {
    this.ambient = mode;
    this.wake();
  }

  /** The hour moved on (the app ticks once a minute): the sun follows, eased. */
  /** The app's minute tick: the light changes only when the hour crosses into another phase, so a tick at rest
   *  draws nothing. */
  setHour(hour: number) {
    if (phaseOf(hour) === phaseOf(this.hour)) return;
    this.hour = hour;
    this.relight(this.opts.reduced ? 0 : LIGHT_SECS);
  }

  private frame(view: View): [THREE.Vector3, number, number, number] {
    const lay = this.layout!;
    if (view.kind === 'district') {
      const d = this.model?.districts.get(view.id);
      if (d) {
        const [at, dist, polar, az] = this.streetFit(d);
        return [at.clone(), dist, polar, az];
      }
    }
    if (view.kind === 'home') {
      const r = this.model?.residents.get(view.id);
      const lot = r?.lot ?? (r?.parent ? this.model?.residents.get(r.parent)?.lot : undefined);
      if (lot) {
        // the house and its porch in view, from 30 m or as far as a narrow canvas needs
        const box = [-3, 3].flatMap((dx) => [-7.1, 0].flatMap((dz) => [0, 6.2].map((y) => new THREE.Vector3(lot.x + dx, y, lot.z + dz))));
        const at = new THREE.Vector3(lot.x, 1.0, lot.z + 1.2);
        return [at, Math.max(HOME_M, this.fitDistance(at, box, HOME_POLAR, FRONT_AZ)), HOME_POLAR, FRONT_AZ];
      }
    }
    if (view.kind === 'place') {
      const p = lay.places;
      const at = { door: p.owner, hall: p.hall, everyone: { x: 0, z: 3.5 }, ideas: p.ideas, yard: p.yard, memory: { x: 0, z: p.memory.z }, disk: p.waterTower }[view.id];
      // memory lane runs across the island: it is seen whole from further back
      return [new THREE.Vector3(at.x, 1.0, at.z), view.id === 'memory' ? 70 : 44, 1.0, 0.3];
    }
    // the whole island in view, from the town's usual angle or turned when a narrow canvas makes that much nearer;
    // the zoom limit backs off with it, so the owner can always see all of it
    const cz = islandCentreZ(lay);
    const at = new THREE.Vector3(0, -2, cz - 1);
    const corners = [-1, 1].flatMap((sx) => [-1, 1].map((sz) => new THREE.Vector3(sx * (lay.halfW - 8), 0, cz + sz * (lay.halfD - 8))));
    const [dist, az] = this.bestFit(at, corners, CITY_POLAR);
    this.controls.maxDistance = Math.max(MAX_DIST_M, dist * 1.25);
    return [at, Math.max(dist, 120), CITY_POLAR, az];
  }

  /** The nearest distance from which every point shows, looking at `at` from `polar` and `az`. */
  private fitDistance(at: THREE.Vector3, points: THREE.Vector3[], polar: number, az: number): number {
    const cam = this.camera.clone();
    const dir = new THREE.Vector3().setFromSphericalCoords(1, polar, az);
    const fits = (dist: number) => {
      cam.position.copy(at).addScaledVector(dir, dist);
      cam.lookAt(at);
      cam.updateMatrixWorld();
      return points.every((p) => {
        const v = p.clone().project(cam);
        return v.z < 1 && Math.abs(v.x) < 0.88 && Math.abs(v.y) < 0.8;
      });
    };
    let lo = this.controls.minDistance,
      hi = this.camera.far / 2;
    for (let i = 0; i < 18; i++) {
      const mid = (lo + hi) / 2;
      if (fits(mid)) hi = mid;
      else lo = mid;
    }
    return hi;
  }

  setLook(night: boolean, reduced: boolean) {
    const changed = night !== this.opts.night;
    this.opts = { ...this.opts, night, reduced };
    this.controls.enableDamping = !reduced;
    this.relight(changed && !reduced ? LIGHT_SECS : 0);
  }

  /** Sun, sky and the night swaps for the hour, eased over `secs`. */
  private relight(secs: number) {
    const { night } = this.opts;
    const lay = this.layout;
    const cz = lay ? islandCentreZ(lay) : 0;
    const sky = this.look.light({ hour: this.hour, night, storm: this.weather.storm, sun: this.sun, hemi: this.hemi, scene: this.scene, renderer: this.renderer, cz, secs }, this.world);
    const page = this.host.closest<HTMLElement>('.town') ?? this.host;
    if (sky) {
      page.style.setProperty('--sky1', sky[0]);
      page.style.setProperty('--sky2', sky[1]);
    } else {
      page.style.removeProperty('--sky1');
      page.style.removeProperty('--sky2');
    }
    if (this.spec) this.homes.sync(this.spec.homes, night);
    this.pipe.invalidateShadow();
    this.invalidate();
  }

  get night() {
    return this.opts.night;
  }

  resize() {
    const w = this.host.clientWidth || 800,
      h = this.host.clientHeight || 600;
    this.pipe.resize(w, h);
    this.labels.setSize(w, h);
    this.project(w, h);
    const db = this.renderer.getDrawingBufferSize(new THREE.Vector2());
    this.look?.resize(db.x, db.y, this.camera.fov);
    this.invalidate();
    // the canvas changed size (the dock opened, the window moved): the view the owner chose is framed again for it
    const size = `${w}x${h}`;
    if (size !== this.size) {
      const was = this.size;
      this.size = size;
      if (was && this.chosen && this.layout && !this.fly) this.go(this.chosen, true);
    }
  }

  private size = '';

  /** Pixels a card covers, on the right (positive) or the left (negative): the town's centre moves into what
   *  is left, so a view frames what it names beside the card, not under it. */
  private inset = 0;

  setInset(px: number) {
    if (px === this.inset) return;
    this.inset = px;
    this.project(this.host.clientWidth || 800, this.host.clientHeight || 600);
  }

  /** The camera's projection for a `w` by `h` canvas, its centre moved off the card: the canvas is the part of a
   *  wider view that the card does not cover, at the same scale. */
  private project(w: number, h: number) {
    const r = Math.abs(this.inset);
    this.camera.aspect = (w + r) / h;
    if (r) this.camera.setViewOffset(w + r, h, this.inset > 0 ? r : 0, 0, w, h);
    else this.camera.clearViewOffset();
    this.camera.updateProjectionMatrix();
    this.invalidate();
  }

  /** Something the town shows changed: one frame. */
  invalidate() {
    this.dirty = true;
    this.wake();
  }

  /** The canvas is the office's while a home's inside shows. */
  private lent = false;

  /** Lends the town's WebGL context to a home's inside, so one context serves both: the canvas moves to `host`, and
   *  the town neither draws nor listens until `reclaim`. */
  lend(host: HTMLElement): { renderer: THREE.WebGLRenderer; pixelRatio: number } {
    this.pause(true);
    this.lent = true;
    this.controls.enabled = false;
    this.hoverOn(null);
    host.append(this.renderer.domElement);
    return { renderer: this.renderer, pixelRatio: Math.min(this.renderer.getPixelRatio(), this.pipe.tier.dpr) };
  }

  /** The inside closed: the canvas comes home, with the town's own renderer state, and the town draws again. */
  reclaim() {
    if (!this.lent) return;
    this.lent = false;
    this.host.prepend(this.renderer.domElement);
    this.pipe.reapply();
    this.renderer.toneMapping = this.look.render.toneMapping;
    this.renderer.shadowMap.type = this.look.render.shadowType;
    this.controls.enabled = true;
    // the light sets the exposure and the sky, which the office may have changed
    this.relight(0);
    this.resize();
    this.pause(false);
  }

  /** Stops drawing while hidden; one frame when shown again. */
  pause(paused: boolean) {
    this.paused = paused;
    if (paused) {
      cancelAnimationFrame(this.raf);
      this.raf = 0;
      this.cancelCarry();
    } else this.invalidate();
  }

  private wake() {
    if (!this.raf && !this.paused && !this.lost && !this.lent) this.raf = requestAnimationFrame(this.onFrame);
  }

  private readonly onFrame = (now: number) => {
    this.raf = 0;
    const t0 = performance.now();
    if (this.tick(now)) this.frameMs = performance.now() - t0;
    if (this.wants(performance.now())) this.wake();
  };

  /** Main-thread time of the last drawn frame, for the budget. */
  frameMs = 0;

  /** Gentle life may run: motion allowed, something alive on screen, and the owner here (or always on). */
  private lifeOn(now: number) {
    if (this.opts.reduced || this.ambient === 'off') return false;
    const alive = this.people.fullCount > 0 || (this.weather.raining && this.camDistance < FAR_M) || this.look.lively;
    return alive && (this.ambient === 'always' || (this.focused && now < this.attendUntil));
  }

  /** Whether another frame is wanted after this one. */
  private wants(now: number) {
    if (this.paused || this.lost || document.hidden) return false;
    return this.dirty || !!this.fly || this.wasMoving || !!this.carry || this.held.size > 0 || this.walking || this.lookMoving || this.lifeOn(now);
  }

  /** What draws now: rest (nothing), ambient (30 fps) or active (60 fps). */
  get mode(): 'rest' | 'ambient' | 'active' {
    if (this.fly || this.wasMoving || this.carry || this.held.size || this.walking || this.lookMoving) return 'active';
    return this.lifeOn(performance.now()) ? 'ambient' : 'rest';
  }

  /** One tick of the loop at `now` ms: draws only when something changed or moves. Returns whether it drew. */
  tick(now: number): boolean {
    const real = (now - (this.last || now)) / 1000;
    const dt = Math.min(0.05, real);
    // held keys and walks follow the clock, so on slow frames a key held half a second still moves half a second's
    // worth and a walk arrives when it said it would; only a long stall is cut short
    const clockDt = Math.min(0.25, real);
    this.last = now;
    let moving = false;
    if (this.fly) {
      this.stepFly(dt);
      moving = true;
    }
    if (this.held.size) {
      this.stepKeys(clockDt);
      moving = true;
    }
    if (this.walking) {
      this.walking = this.people.step!(clockDt, this.opts.reduced, this.t);
      for (const w of this.people.walkers?.() ?? []) this.words.follow(w.id, w.x, w.z);
      this.dirty = true;
    }
    if (this.controls.update() || this.cameraMoved) moving = true;
    this.cameraMoved = false;
    // at 30 fps every other display frame is skipped; a 4 ms slack keeps a 60 Hz display from drifting to 20 fps
    const ambient = this.lifeOn(now) && now - this.lastAmbient >= AMBIENT_MS - 4;
    // one more frame after a move, with the labels untangled
    if (!moving && this.wasMoving) this.dirty = true;
    this.wasMoving = moving;
    if (!this.dirty && !moving && !ambient && !this.lookMoving) return false;
    // the camera stepped; a faster display skips the draw (a 2 ms slack keeps 60 Hz at 60)
    if (!this.dirty && now - this.lastDrawAt < ACTIVE_MS - 2) return false;
    let adt = 0;
    if (ambient) {
      this.lastAmbient = now;
      adt = AMBIENT_MS / 1000;
      this.t += adt;
      this.people.animate(this.t, false);
    }
    this.lookMoving = this.look.step(this.t, dt, this.opts.reduced);
    this.weather.step(this.t, adt, this.opts.night);
    // a camera move can change tiers: recompute the scene when it settles a little
    if (moving || this.dirty) this.maybeRetier();
    this.weather.setDistance(this.camDistance);
    // labels are decluttered when the camera rests, and every few frames while it moves
    this.render(!moving || ++this.movingFrames % 6 === 0);
    if (this.probe && this.lastDrawAt) this.probe.push(now - this.lastDrawAt);
    this.lastDrawAt = now;
    return true;
  }

  private retierAt = new THREE.Vector3(Infinity, 0, 0);

  /** Tiers are recomputed after the camera moves a share of its distance: well inside the 15% tier band. */
  private maybeRetier() {
    if (this.camera.position.distanceTo(this.retierAt) < Math.max(2, RETIER_SHARE * this.camDistance)) return;
    this.retierAt.copy(this.camera.position);
    if (this.refresh()) this.invalidate();
  }

  private movingFrames = 0;
  private wasMoving = false;

  render(declutter = true) {
    this.dirty = false;
    this.look.view(this.camDistance);
    this.pipe.render(
      this.scene,
      this.camera,
      this.look.sunDir,
      () => this.look.before(this.renderer, this.scene, this.camera, this.pipe.tier, this.opts.night),
      () => this.look.after(this.renderer),
    );
    this.labels.render(this.scene, this.camera);
    if (declutter) this.words.declutter(this.camDistance);
    this.drawn++;
  }

  /** A speech bubble over a resident; false when its name is not on screen. */
  say(id: string, text: string): boolean {
    return this.words.say(id, text);
  }

  /** Who is over at someone else's place to talk, and the timers that send them back. */
  private visits = new Map<string, { x: number; z: number; yaw: number }>();
  private visitTimers = new Map<string, number>();

  /** Resident `from` walks over to `to`, talks a while, then walks back. Answers the seconds until it is there,
   *  or null when either isn't drawn or the two share a home. */
  /** Whether resident `id` is on its way somewhere now. */
  isWalking(id: string): boolean {
    for (const w of this.people.walkers?.() ?? []) if (w.id === id) return true;
    return false;
  }

  visit(from: string, to: string): number | null {
    const a = this.spec?.residents.get(`res:${from}`),
      b = this.spec?.residents.get(`res:${to}`);
    // someone in the same home just speaks up; a walk is for another home
    if (!a || !b || from === to || Math.hypot(a.x - b.x, a.z - b.z) < VISIT_NEAR_M) return null;
    const side = a.x <= b.x ? -1 : 1;
    const at = { x: b.x + side * 1.2, z: b.z + 0.9 };
    const there = this.opts.reduced ? 0 : walkSecs(Math.hypot(at.x - a.x, at.z - a.z));
    this.visits.set(from, { ...at, yaw: Math.atan2(b.x - at.x, b.z - at.z) });
    clearTimeout(this.visitTimers.get(from));
    // the visit lasts VISIT_MS past the arrival: a walk still going when the clock says it should be over waits
    const end = () => {
      if (this.isWalking(from)) return this.visitTimers.set(from, window.setTimeout(end, 250));
      this.visitTimers.set(
        from,
        window.setTimeout(() => {
          this.visits.delete(from);
          this.visitTimers.delete(from);
          if (this.refresh()) this.invalidate();
        }, VISIT_MS),
      );
    };
    this.visitTimers.set(from, window.setTimeout(end, there * 1000));
    if (this.refresh()) this.invalidate();
    return there;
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
    return this.people.fullCount;
  }

  get spec_() {
    return this.spec;
  }

  dispose() {
    cancelAnimationFrame(this.raf);
    cancelAnimationFrame(this.hoverRaf);
    this.raf = this.hoverRaf = 0;
    this.paused = true;
    window.removeEventListener('blur', this.onBlur);
    window.removeEventListener('pointerdown', this.onOptionDrag, true);
    for (const t of this.visitTimers.values()) clearTimeout(t);
    window.removeEventListener('focus', this.onFocus);
    for (const ev of ['pointermove', 'pointerdown', 'wheel', 'keydown'] as const) window.removeEventListener(ev, this.onInput);
    if (!this.dropped) this.dropLook();
    this.words.dispose();
    this.ghost.geometry.dispose();
    (this.ghost.material as THREE.Material).dispose();
    this.env?.dispose();
    this.controls.dispose();
    this.renderer.domElement.removeEventListener('webglcontextlost', this.onLost);
    this.renderer.domElement.removeEventListener('webglcontextrestored', this.onRestored);
    this.pipe.dispose();
    this.labels.domElement.remove();
  }
}

