// A town's look: how the scene data (layout, homes, residents, roadblocks) becomes meshes and light. The stage
// draws through one look and never reaches into its textures or materials, so the block look and the smooth
// look swap without touching the model, the spec, the labels, the tree or the page.
import * as THREE from 'three';
import { Homes } from './homes';
import { disposeTownKit, makeTownKit } from './kit';
import type { TownLayout } from './layout';
import type { TownModel } from './model';
import type { Tier } from './pipeline';
import type { HomeNode, ResidentNode } from './spec';
import { ToyPeople } from './toy-people';
import type { DistrictView, PlaqueView, ResidentView, Summary } from './types';
import { voxelLook } from './voxel/look';
import { Weather } from './weather';
import { buildWorld, disposeWorld, drawEveryone, drawOwnerBoard, setTank, type WorldParts } from './world';
import { tankLevel } from './tank';

export type LookName = 'blocks' | 'smooth';

/** The static town: built once per layout, then told what loom's numbers are now. */
export interface LookWorld {
  readonly group: THREE.Object3D;
  /** Shows loom's numbers in place (the boards, the water tower, and in the block look each tower, the hall's
   *  banners, the yard's sheds and memory lane's plaques). Says what changed on screen: a shape (the shadows draw
   *  again), only paint, or nothing (no frame is drawn). */
  show(summary: Summary, districts: DistrictView[], plaques: PlaqueView[]): Shown;
}

export type Shown = 'shape' | 'paint' | null;

export { tankLevel };

export interface LookHomes {
  readonly group: THREE.Object3D;
  /** Brings the homes to `homes`; true when their shapes were rebuilt (the shadows are drawn again). */
  sync(homes: Map<string, HomeNode>, night: boolean): boolean;
  dispose(): void;
}

/** Every resident in the district and street tiers. */
export interface LookPeople {
  readonly group: THREE.Object3D;
  sync(nodes: Iterable<ResidentNode>, reduced: boolean): void;
  /** Moves the street tier to time `t`. */
  animate(t: number, reduced: boolean): void;
  /** Walks whoever is on the way to a new spot `dt` seconds on; true while someone still walks. Looks without
   *  walking put residents straight on their spot. */
  step?(dt: number, reduced: boolean, t: number): boolean;
  /** Someone is on the way to a new spot. */
  readonly walking?: boolean;
  /** Where each walking body is now, for its tag. */
  walkers?(): Iterable<{ id: string; x: number; z: number }>;
  readonly fullCount: number;
  dispose(): void;
}

export interface LookWeather {
  readonly group: THREE.Object3D;
  sync(model: TownModel, lay: TownLayout): void;
  readonly raining: boolean;
  readonly storm: boolean;
  /** Moves the rain and the bolt to ambient time `t`, `dt` seconds after the last step. */
  step(t: number, dt: number, night: boolean): void;
  setDistance(d: number): void;
  dispose(): void;
}

/** How the renderer is set up for a look. */
export interface LookRender {
  toneMapping: THREE.ToneMapping;
  shadowType: THREE.ShadowMapType;
  /** An image-based environment for the standard materials. */
  env: boolean;
  /** Scene fog from and to (metres); null when the materials fog themselves. */
  fog: [number, number] | null;
}

export interface LightContext {
  /** The hour of the day, 0 to 24, local time. */
  hour: number;
  night: boolean;
  storm: boolean;
  sun: THREE.DirectionalLight;
  hemi: THREE.HemisphereLight;
  scene: THREE.Scene;
  renderer: THREE.WebGLRenderer;
  /** The island's centre on z. */
  cz: number;
  /** Seconds to ease into this light; 0 jumps. */
  secs: number;
}

export interface LookInstance {
  readonly name: LookName;
  readonly render: LookRender;
  /** The look's own scene pieces (sky, glow, selection cues), added once with the look. */
  readonly extras: THREE.Object3D;
  /** Where the sun is, as a direction; live while the light eases. */
  readonly sunDir: THREE.Vector3;
  world(lay: TownLayout, districts: DistrictView[], plaques: PlaqueView[], homesAt: ResidentView[], summary: Summary): LookWorld;
  /** What the world is built from, not just shown: a change to it builds the world again. */
  worldKey(districts: DistrictView[], plaques: PlaqueView[], homesAt: ResidentView[], summary: Summary): string;
  disposeWorld(w: LookWorld): void;
  /** Readies a new world before its first frame (the block look bakes its light field). */
  prepare(w: LookWorld): void;
  /** Set by the stage: work the look finished between frames (a light field baked in steps) needs a frame. */
  redraw: () => void;
  homes(capacity: number): LookHomes;
  people(capacity: number): LookPeople;
  weather(): LookWeather;
  /** Sun, sky, fog and the night swaps; returns the sky's two colours, or null to keep the page's. */
  light(c: LightContext, world: LookWorld | null): [string, string] | null;
  /** One drawn frame: `t` is ambient time (still while motion rests), `dt` real seconds. True while the look is
   *  still changing on its own (the light easing to a new hour). */
  step(t: number, dt: number, reduced: boolean): boolean;
  /** The pointer is over resident `id` (or nothing); true when the cue changed. */
  hover(id: string | null): boolean;
  /** Resident `id` is selected (or nothing); true when the cue changed. */
  select(id: string | null): boolean;
  /** True while a cue moves on its own (the selection ring breathes): ambient frames. */
  readonly lively: boolean;
  /** The quality tier changed. */
  tier(t: Tier): void;
  /** The camera is `distance` metres from what it frames: the haze keeps the same depth at every zoom. */
  view(distance: number): void;
  /** Passes into targets of their own, before the frame (the night bloom's glow and blur on High). */
  before(renderer: THREE.WebGLRenderer, scene: THREE.Scene, camera: THREE.Camera, tier: Tier, night: boolean): void;
  /** Passes over the finished frame, in the same pass as the frame (the bloom added on top). */
  after(renderer: THREE.WebGLRenderer): void;
  /** The drawing buffer is `w` x `h` pixels under a camera of `fov` degrees. */
  resize(w: number, h: number, fov: number): void;
  /** A hidden group holding one of each kind of mesh the look can draw, so every shader compiles at load. */
  warmup(): THREE.Object3D;
  dispose(): void;
}

/** Makes one instance per stage. */
export type TownLook = () => LookInstance;

/** The first, smooth look: rounded toy-town shapes and canvas textures. */
export const toyLook: TownLook = () => {
  const kit = makeTownKit();
  const parts = new WeakMap<LookWorld, WorldParts>();
  const sunDir = new THREE.Vector3(-50, 110, 70).normalize();
  return {
    name: 'smooth',
    render: { toneMapping: THREE.ACESFilmicToneMapping, shadowType: THREE.PCFSoftShadowMap, env: true, fog: [300, 900] },
    extras: new THREE.Group(),
    sunDir,
    prepare() {},
    redraw() {},
    world(lay, districts, plaques, homesAt) {
      const p = buildWorld(kit, lay, districts, plaques, homesAt);
      const shown: { need?: number; everyone?: string; tank?: number } = {};
      const w: LookWorld = {
        group: p.group,
        show(s) {
          let out: Shown = null;
          if (shown.need !== s.need_you) drawOwnerBoard(p.ownerBoard, (shown.need = s.need_you)), (out = 'paint');
          const msg = s.everyone ? `${s.everyone.from}|${s.everyone.at}|${s.everyone.text}` : '';
          if (shown.everyone !== msg) (shown.everyone = msg), drawEveryone(p.everyone, s.everyone), (out = 'paint');
          const tank = s.disk_free_gb === undefined ? undefined : tankLevel(s.disk_free_gb);
          if (tank !== undefined && shown.tank !== tank) setTank(p.tank, (shown.tank = tank)), (out = 'paint');
          return out;
        },
      };
      parts.set(w, p);
      return w;
    },
    // the smooth town draws its counts into its one build, so any of them builds it again
    worldKey: (districts, plaques, homesAt) => JSON.stringify([districts, plaques, homesAt.map((r) => [r.district, r.lot!.x])]),
    disposeWorld(w) {
      const p = parts.get(w);
      if (p) disposeWorld(p);
    },
    homes: (capacity) => new Homes(kit, capacity),
    people: (capacity) => new ToyPeople(capacity),
    weather: () => new Weather(kit),
    light({ night, sun, hemi, scene, renderer }, world) {
      if (night) {
        sun.color.set('#9DB4FF');
        sun.intensity = 0.42;
        sunDir.set(-60, 90, 50).normalize();
        hemi.color.set('#3C5282');
        hemi.groundColor.set('#141A26');
        hemi.intensity = 0.4;
        renderer.toneMappingExposure = 1.05;
        scene.fog!.color.set('#0E1424');
        scene.environmentIntensity = 0.18;
      } else {
        // mid-morning sun, as in the designer's town
        sun.color.set('#FFF3E0');
        sun.intensity = 3.1;
        sunDir.set(-50, 110, 70).normalize();
        hemi.color.set('#CFE8FF');
        hemi.groundColor.set('#93B373');
        hemi.intensity = 0.7;
        renderer.toneMappingExposure = 1.0;
        scene.fog!.color.set('#E8F3F6');
        scene.environmentIntensity = 0.3;
      }
      kit.M.tower.map = night ? kit.T.towerNight : kit.T.towerDay;
      kit.M.tower.needsUpdate = true;
      kit.M.bulb.emissiveIntensity = night ? 2.2 : 0;
      kit.M.water.color.set(night ? '#1C3456' : '#6FC1D6');
      kit.M.foam.opacity = night ? 0.18 : 0.55;
      const p = world && parts.get(world);
      if (p) p.pools.visible = night;
      return null;
    },
    step: () => false,
    hover: () => false,
    select: () => false,
    lively: false,
    tier() {},
    view() {},
    before() {},
    after() {},
    resize() {},
    warmup: () => new THREE.Group(),
    dispose: () => disposeTownKit(kit),
  };
};

export const LOOKS: Record<LookName, TownLook> = { blocks: voxelLook, smooth: toyLook };
