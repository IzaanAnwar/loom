// A town's look: how the scene data (layout, homes, residents, roadblocks) becomes meshes and light. The stage
// draws through one look and never reaches into its textures or materials, so the block look and the smooth
// look swap without touching the model, the spec, the labels, the tree or the page.
import * as THREE from 'three';
import { Homes } from './homes';
import { disposeTownKit, makeTownKit } from './kit';
import type { TownLayout } from './layout';
import type { TownModel } from './model';
import type { HomeNode, ResidentNode } from './spec';
import { ToyPeople } from './toy-people';
import type { DistrictView, PlaqueView, ResidentView, Summary } from './types';
import { voxelLook } from './voxel/look';
import { Weather } from './weather';
import { buildWorld, disposeWorld, drawEveryone, drawOwnerBoard, setTank, type WorldParts } from './world';

export type LookName = 'blocks' | 'smooth';

/** The static town: built once per layout, then told what loom's numbers are now. */
export interface LookWorld {
  readonly group: THREE.Object3D;
  /** Shows the summary's numbers (the owner's board, the plaza board, the water tower). */
  show(summary: Summary): void;
}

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
  readonly fullCount: number;
  dispose(): void;
}

export interface LookWeather {
  readonly group: THREE.Object3D;
  sync(model: TownModel, lay: TownLayout): void;
  readonly raining: boolean;
  readonly storm: boolean;
  step(dt: number): void;
  setDistance(d: number): void;
  dispose(): void;
}

/** How the renderer is set up for a look. */
export interface LookRender {
  toneMapping: THREE.ToneMapping;
  shadowType: THREE.ShadowMapType;
  /** An image-based environment for the standard materials. */
  env: boolean;
  fog: [number, number];
}

export interface LightContext {
  night: boolean;
  storm: boolean;
  sun: THREE.DirectionalLight;
  hemi: THREE.HemisphereLight;
  scene: THREE.Scene;
  renderer: THREE.WebGLRenderer;
  /** The island's centre on z. */
  cz: number;
}

export interface LookInstance {
  readonly name: LookName;
  readonly render: LookRender;
  world(lay: TownLayout, districts: DistrictView[], plaques: PlaqueView[], homesAt: ResidentView[], summary: Summary): LookWorld;
  /** The summary numbers the world is built from (not just shown), so a change rebuilds it. */
  worldKey(summary: Summary): unknown;
  disposeWorld(w: LookWorld): void;
  homes(capacity: number): LookHomes;
  people(capacity: number): LookPeople;
  weather(): LookWeather;
  /** Sun, sky, fog and the night swaps; returns the sky's two colours, or null to keep the page's. */
  light(c: LightContext, world: LookWorld | null): [string, string] | null;
  /** Ambient motion of the look's own pieces (water, smoke, the fountain), at time `t`. */
  step(t: number, reduced: boolean): void;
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
  return {
    name: 'smooth',
    render: { toneMapping: THREE.ACESFilmicToneMapping, shadowType: THREE.PCFSoftShadowMap, env: true, fog: [300, 900] },
    world(lay, districts, plaques, homesAt) {
      const p = buildWorld(kit, lay, districts, plaques, homesAt);
      const w: LookWorld = {
        group: p.group,
        show(s) {
          drawOwnerBoard(p.ownerBoard, s.need_you);
          drawEveryone(p.everyone, s.everyone);
          if (s.disk_free_gb !== undefined) setTank(p.tank, s.disk_free_gb);
        },
      };
      parts.set(w, p);
      return w;
    },
    worldKey: () => null,
    disposeWorld(w) {
      const p = parts.get(w);
      if (p) disposeWorld(p);
    },
    homes: (capacity) => new Homes(kit, capacity),
    people: (capacity) => new ToyPeople(capacity),
    weather: () => new Weather(kit),
    light({ night, sun, hemi, scene, renderer, cz }, world) {
      if (night) {
        sun.color.set('#9DB4FF');
        sun.intensity = 0.42;
        sun.position.set(-60, 90, cz + 50);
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
        sun.position.set(-50, 110, cz + 70);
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
    step() {},
    warmup: () => new THREE.Group(),
    dispose: () => disposeTownKit(kit),
  };
};

export const LOOKS: Record<LookName, TownLook> = { blocks: voxelLook, smooth: toyLook };
