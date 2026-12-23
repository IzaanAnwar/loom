// A town's look: how the scene data (layout, homes, residents, roadblocks) becomes meshes. The stage draws through
// one look and never reaches into its textures or materials, so another look (a voxel one, say) can replace this
// one without touching the model, the spec, the labels, the tree or the page. Full characters still come from the
// office's rigs (`characters.ts`) for every look.
import type * as THREE from 'three';
import { Figures } from './figures';
import { Homes } from './homes';
import { disposeTownKit, makeTownKit } from './kit';
import type { TownLayout } from './layout';
import type { TownModel } from './model';
import type { HomeNode, ResidentNode } from './spec';
import type { DistrictView, PlaqueView, ResidentView, Summary } from './types';
import { Weather } from './weather';
import { buildWorld, disposeWorld, drawEveryone, drawOwnerBoard, setTank, type WorldParts } from './world';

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

export interface LookFigures {
  readonly group: THREE.Object3D;
  /** Draws every district-tier resident. */
  sync(nodes: Iterable<ResidentNode>): void;
  dispose(): void;
}

export interface LookWeather {
  readonly group: THREE.Object3D;
  sync(model: TownModel, lay: TownLayout): void;
  readonly raining: boolean;
  step(dt: number): void;
  setDistance(d: number): void;
  dispose(): void;
}

export interface LookInstance {
  world(lay: TownLayout, districts: DistrictView[], plaques: PlaqueView[], homesAt: ResidentView[]): LookWorld;
  disposeWorld(w: LookWorld): void;
  homes(capacity: number): LookHomes;
  figures(capacity: number): LookFigures;
  weather(): LookWeather;
  /** Night swaps: lit towers and bulbs, dark water, light pools on. */
  setNight(night: boolean, world: LookWorld | null): void;
  dispose(): void;
}

/** Makes one instance per stage. */
export type TownLook = () => LookInstance;

/** The designer's first look: rounded toy-town shapes and canvas textures. */
export const toyLook: TownLook = () => {
  const kit = makeTownKit();
  const parts = new WeakMap<LookWorld, WorldParts>();
  return {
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
    disposeWorld(w) {
      const p = parts.get(w);
      if (p) disposeWorld(p);
    },
    homes: (capacity) => new Homes(kit, capacity),
    figures: (capacity) => new Figures(capacity),
    weather: () => new Weather(kit),
    setNight(night, world) {
      kit.M.tower.map = night ? kit.T.towerNight : kit.T.towerDay;
      kit.M.tower.needsUpdate = true;
      kit.M.bulb.emissiveIntensity = night ? 2.2 : 0;
      kit.M.water.color.set(night ? '#1C3456' : '#6FC1D6');
      kit.M.foam.opacity = night ? 0.18 : 0.55;
      const p = world && parts.get(world);
      if (p) p.pools.visible = night;
    },
    dispose: () => disposeTownKit(kit),
  };
};
