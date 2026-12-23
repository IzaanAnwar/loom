// The block look: the same town, data and places as the smooth look, built from blocks in the style of a voxel
// game (all our own art: one atlas painted in code, one sign sheet). Static blocks merge into chunk meshes,
// residents are two instanced draws, and night lights up windows and lamps instead of a bloom pass.
import * as THREE from 'three';
import type { LookInstance, LookWorld, TownLook } from '../look';
import { paintAtlas } from './atlas';
import { Blocks, makeMaterials } from './blocks';
import { VoxelHomes } from './homes';
import { VoxelPeople } from './people';
import { SignSheet } from './signs';
import { VoxelWeather } from './weather';
import { buildWorld, disposeWorld, drawEveryone, drawOwnerBoard, lightWorld, setTank, type VoxelWorld } from './world';

const SKY = {
  day: { top: '#7DC3F0', bot: '#FFF0D2', sun: '#FFE4BE', hemiSky: '#CFE6FF', hemiGround: '#9DB96E', water: '#FFFFFF' },
  night: { top: '#0A1130', bot: '#24315A', sun: '#9DB4FF', hemiSky: '#3E5486', hemiGround: '#161B28', water: '#6E94C8' },
  storm: { top: '#4C5462', bot: '#9AA2AC', sun: '#D9E0EA', hemiSky: '#9AA6B4', hemiGround: '#66755E', water: '#A9B8BE' },
  stormNight: { top: '#10141C', bot: '#262D38', sun: '#7F8CA8', hemiSky: '#2A3242', hemiGround: '#151A22', water: '#4A5A6E' },
};
/** The sun's height by day: mid-morning, as in the designer's town. */
const DAY_ELEV = Math.sin(Math.PI * ((10.5 - 6) / 13.5));

export const voxelLook: TownLook = () => {
  const atlas = paintAtlas();
  const signs = new SignSheet();
  const M = makeMaterials(atlas, signs.texture);
  const shared = new Set<THREE.Material>([M.solid, M.glass, M.water, M.cloud]);
  const parts = new WeakMap<LookWorld, VoxelWorld>();
  let homes: VoxelHomes | null = null;
  let weather: VoxelWeather | null = null;
  let jet: THREE.Mesh | null = null;
  const look: LookInstance = {
    name: 'blocks',
    render: { toneMapping: THREE.NeutralToneMapping, shadowType: THREE.PCFShadowMap, env: false, fog: [300, 700] },
    world(lay, districts, plaques, homesAt, summary) {
      const v = buildWorld(M, signs, lay, districts, plaques, homesAt, summary);
      jet = v.jet;
      const w: LookWorld = {
        group: v.group,
        show(s) {
          if (v.ownerBoard && v.shown.need !== s.need_you) drawOwnerBoard(signs, v.ownerBoard, (v.shown.need = s.need_you));
          const msg = s.everyone ? `${s.everyone.from}|${s.everyone.at}|${s.everyone.text}` : '';
          if (v.everyone && v.shown.everyone !== msg) {
            v.shown.everyone = msg;
            drawEveryone(signs, v.everyone, s.everyone);
          }
          if (s.disk_free_gb !== undefined && v.shown.disk !== s.disk_free_gb) setTank(v.tank, (v.shown.disk = s.disk_free_gb));
        },
      };
      parts.set(w, v);
      return w;
    },
    // banners, idea notes and yard sheds are built from these counts
    worldKey: (s) => [s.laws, s.ideas, s.yard],
    disposeWorld(w) {
      const v = parts.get(w);
      if (v) disposeWorld(v, shared);
    },
    homes: (capacity) => (homes = new VoxelHomes(M, signs, capacity)),
    people: (capacity) => new VoxelPeople(M, capacity),
    weather: () => (weather = new VoxelWeather(M)),
    light({ night, storm, sun, hemi, scene, renderer, cz }, world) {
      const k = storm ? (night ? SKY.stormNight : SKY.storm) : night ? SKY.night : SKY.day;
      if (night) {
        sun.position.set(-60, 90, cz + 50);
        sun.intensity = storm ? 0.35 : 0.7;
        hemi.intensity = storm ? 0.7 : 0.95;
      } else {
        sun.position.set(Math.cos(Math.asin(DAY_ELEV)) * 110, 30 + DAY_ELEV * 110, cz + 70);
        sun.intensity = (storm ? 0.3 : 1) * (2.1 + DAY_ELEV * 1.1);
        hemi.intensity = storm ? 0.95 : 1.15 + DAY_ELEV * 0.2;
      }
      sun.color.set(k.sun);
      hemi.color.set(k.hemiSky);
      hemi.groundColor.set(k.hemiGround);
      scene.fog!.color.set(k.bot);
      M.water.color.set(k.water);
      M.water.emissive.set(night ? '#14365C' : '#000000');
      M.glowBoost.value = night ? 1.55 : 1.0;
      if (weather) {
        weather.rainMat.color.set(night ? '#7F93AE' : '#D6E6F2');
        weather.splashMat.color.set(night ? '#7F93AE' : '#E8F1F8');
      }
      const v = world && parts.get(world);
      if (v) lightWorld(v, night, storm);
      renderer.toneMappingExposure = night ? 1.1 : 1.0;
      return [k.top, k.bot];
    },
    step(t, reduced) {
      M.time.value = reduced ? 0 : t;
      homes?.step(t);
      if (jet) jet.scale.y = 1.0 + (reduced ? 0 : Math.round(Math.sin(t * 3) * 2) * 0.0625);
    },
    warmup() {
      // one of each program the look can draw: plain and instanced block meshes, rain, splashes, wet ground,
      // lamp pools and free-lot outlines
      const g = new THREE.Group();
      const geo = new Blocks().box(0, 0, 0, 1, 1, 1, 'white').geometry();
      for (const mat of shared) {
        g.add(new THREE.Mesh(geo, mat));
        const im = new THREE.InstancedMesh(geo, mat, 1);
        im.setColorAt(0, new THREE.Color('#ffffff'));
        g.add(im, new THREE.InstancedMesh(geo, mat, 1));
      }
      const basics = [
        new THREE.MeshBasicMaterial({ transparent: true, depthWrite: false }),
        new THREE.MeshBasicMaterial({ vertexColors: true, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false, toneMapped: false }),
      ];
      for (const mat of basics) g.add(new THREE.Mesh(geo, mat), new THREE.InstancedMesh(geo, mat, 1));
      g.userData.dispose = () => {
        geo.dispose();
        for (const m of basics) m.dispose();
        g.traverse((o) => o instanceof THREE.InstancedMesh && o.dispose());
      };
      return g;
    },
    dispose() {
      M.dispose();
      atlas.dispose();
      signs.dispose();
    },
  };
  return look;
};
