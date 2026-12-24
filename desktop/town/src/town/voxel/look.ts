// The block look: the same town, data and places as the smooth look, built from blocks in the style of a voxel
// game (all our own art: one atlas painted in code, one sign sheet). Static blocks merge into chunk meshes,
// residents are two instanced draws and a blob each, and the light comes from a baked light field, an eased sky
// and the materials' own fog and grade: no post chain, and a half-size bloom only on High at night.
import * as THREE from 'three';
import { tankLevel, type LookHomes, type LookInstance, type LookWorld, type TownLook } from '../look';
import { paintAtlas } from './atlas';
import { Bloom } from './bloom';
import { Blocks, makeMaterials } from './blocks';
import { LightField } from './field';
import { Glow } from './glow';
import { markCentre, VoxelHomes } from './homes';
import { VoxelPeople } from './people';
import { Selection } from './select';
import { makeUniforms } from './shader';
import { SignSheet } from './signs';
import { Light, lightingFor, makeSky } from './sky';
import { seaMaterial } from './water';
import { rainMat, splashMat, VoxelWeather } from './weather';
import { allLamps, buildWorld, disposeWorld, drawEveryone, drawOwnerBoard, floorsFit, lightWorld, setTank, showCounts, type VoxelWorld } from './world';

// haze from 0.6 to 2.1 times the camera's distance: the far side of a district softens, the horizon goes
const HAZE_FROM = 0.6,
  HAZE_TO = 2.1;

export const voxelLook: TownLook = () => {
  const U = makeUniforms();
  const atlas = paintAtlas();
  const signs = new SignSheet();
  const M = makeMaterials(atlas, signs.texture, U);
  const sea = seaMaterial(U);
  const shared = new Set<THREE.Material>([M.solid, M.solidInstanced, M.glass, M.water, M.cloud, M.cloudDepth, M.highlight, sea]);
  const field = new LightField(U);
  const sky = makeSky(U);
  const glow = new Glow();
  const selection = new Selection(M);
  const bloom = new Bloom(U);
  const extras = new THREE.Group();
  extras.add(sky.mesh, glow.points, selection.group);
  const parts = new WeakMap<LookWorld, VoxelWorld>();
  let world: VoxelWorld | null = null;
  let homes: VoxelHomes | null = null;
  let people: VoxelPeople | null = null;
  let light: Light | null = null;
  let lit = { night: false, storm: false };
  let fieldDirty = false;
  let glowDirty = true;

  const dynamics = (): THREE.Mesh[] => [...(homes?.meshes() ?? []), ...(world ? [world.floors.day] : [])];
  // one soft sprite per light source that is on
  const relight = () => {
    glowDirty = false;
    glow.clear();
    const { night, storm } = lit;
    if (world && (night || storm))
      for (const l of allLamps(world)) {
        if (!l.small) glow.add(l.x, 3.45, l.z, '#FFC27A', 4.2);
        else if (night) glow.add(l.x, 0.84, l.z, '#FFB861', 0.9);
      }
    if (night) {
      for (const c of homes?.litWindows() ?? []) glow.add(c.x, c.y, c.z, '#FFC46E', 2.6);
      for (const w of world?.ownerWins ?? []) {
        const c = markCentre(w);
        glow.add(c.x, c.y, c.z, '#FFC46E', 2.8);
      }
    }
    glow.commit(night ? 1 : storm ? 0.55 : 0);
  };

  // the field rides along for tests and the budget (its bake times)
  const look: LookInstance & { field: LightField } = {
    field,
    name: 'blocks',
    render: { toneMapping: THREE.NoToneMapping, shadowType: THREE.PCFShadowMap, env: false, fog: null },
    extras,
    sunDir: U.sunDir.value,
    world(lay, districts, plaques, homesAt, summary) {
      const v = buildWorld(M, sea, signs, lay, districts, plaques, homesAt, summary);
      world = v;
      const w: LookWorld = {
        group: v.group,
        show(s, districts, plaques) {
          const counts = showCounts(v, M, signs, lay, districts, plaques, s);
          // a new floor shades its street (the field); a new plaque brings its flame (the glow)
          if (counts.floors) fieldDirty = true;
          if (counts.parts) glowDirty = true;
          const shaped = counts.parts || counts.floors;
          let painted = false;
          if (v.ownerBoard && v.shown.need !== s.need_you) drawOwnerBoard(signs, v.ownerBoard, (v.shown.need = s.need_you)), (painted = true);
          const msg = s.everyone ? `${s.everyone.from}|${s.everyone.at}|${s.everyone.text}` : '';
          if (v.everyone && v.shown.everyone !== msg) {
            v.shown.everyone = msg;
            drawEveryone(signs, v.everyone, s.everyone);
            painted = true;
          }
          const tank = s.disk_free_gb === undefined ? undefined : tankLevel(s.disk_free_gb);
          if (tank !== undefined && v.shown.disk !== tank) setTank(v.tank, (v.shown.disk = tank)), (painted = true);
          return shaped ? 'shape' : painted ? 'paint' : null;
        },
      };
      parts.set(w, v);
      return w;
    },
    // the layout: where each district, its lots and the homes on them stand; counts are parts shown in place, and
    // a tower that outgrew its spare floors builds the world again
    worldKey: (districts, _plaques, homesAt) =>
      JSON.stringify([districts.map((d) => [d.id, d.name, d.hue, d.x, d.z, d.lots]), homesAt.map((r) => [r.district, r.lot!.x]), world && !floorsFit(world, districts) ? districts.map((d) => d.shipped) : 0]),
    disposeWorld(w) {
      const v = parts.get(w);
      if (!v) return;
      disposeWorld(v, shared);
      if (world === v) world = null;
    },
    redraw() {},
    prepare(w) {
      const v = parts.get(w);
      if (!v) return;
      field.cover(v.field.x0, v.field.z0, v.field.size);
      field.bake(v.chunks, dynamics(), U.sunDir.value);
      fieldDirty = false;
      glowDirty = true;
    },
    homes(capacity) {
      const h = (homes = new VoxelHomes(M, signs, capacity));
      // a rebuilt home changes the light field; any change can light or darken windows
      const wrapped: LookHomes = {
        group: h.group,
        sync(nodes, night) {
          const rebuilt = h.sync(nodes, night);
          if (rebuilt) fieldDirty = true;
          glowDirty = true;
          return rebuilt;
        },
        dispose: () => h.dispose(),
      };
      return wrapped;
    },
    people: (capacity) => (people = new VoxelPeople(M, capacity, (x, z, feet) => field.groundUnder(x, z, feet, 0.13))),
    weather: () => new VoxelWeather(M),
    light({ hour, night, storm, sun, hemi, secs }, w) {
      if (!light) {
        light = new Light(U, sky, sun, hemi);
        light.onSun = (dir) => field.sun(dir);
      }
      const target = lightingFor({ hour, night, storm });
      light.set(target, secs);
      lit = { night, storm };
      const v = w && parts.get(w);
      if (v) lightWorld(v, night, storm);
      glowDirty = true;
      return [`#${target.top.getHexString()}`, `#${target.bot.getHexString()}`];
    },
    step(t, dt, reduced) {
      U.time.value = reduced ? 0 : t;
      homes?.step(t);
      if (world) world.jet.scale.y = 1.0 + (reduced ? 0 : Math.round(Math.sin(t * 3) * 2) * 0.0625);
      // a home or a floor changed: the field bakes a step per task between frames, then asks for one frame
      if (fieldDirty && world) {
        field.bakeLater(world.chunks, dynamics(), U.sunDir.value, () => look.redraw());
        fieldDirty = false;
      }
      if (glowDirty) relight();
      if (people) selection.step(t, people);
      return light ? light.step(dt) : false;
    },
    hover: (id) => selection.hover(id, { home: (r) => homes?.home(r) ?? null }),
    select: (id) => selection.pick(id),
    get lively() {
      return selection.moving;
    },
    tier(t) {
      // without a shadow map, buildings and trees take their sun shadow from the light field
      U.fieldShadow.value = t.shadow ? 0 : 1;
      if (!t.bloom) bloom.drop();
    },
    view(distance) {
      U.fogRange.value.x = distance * HAZE_FROM;
      U.fogRange.value.y = distance * HAZE_TO;
    },
    before(renderer, scene, camera, t, night) {
      signs.flush(renderer);
      if (t.bloom && night) bloom.prepare(renderer, scene, camera);
      else bloom.drop();
    },
    after(renderer) {
      if (bloom.active) bloom.composite(renderer);
    },
    resize(w, h, fov) {
      U.res.value.set(w, h);
      glow.resize(h, fov);
    },
    warmup() {
      // one of each program the look can draw: block meshes plain and instanced, the sea, rain, splashes, blobs,
      // the outline and the lamp pools; the sky, glow and selection are already in the scene
      const g = new THREE.Group();
      const geo = new Blocks().box(0, 0, 0, 1, 1, 1, 'white').geometry();
      for (const mat of shared) {
        g.add(new THREE.Mesh(geo, mat));
        const im = new THREE.InstancedMesh(geo, mat, 1);
        im.setColorAt(0, new THREE.Color('#ffffff'));
        g.add(im, new THREE.InstancedMesh(geo, mat, 1));
      }
      const rain = new THREE.InstancedBufferGeometry();
      rain.setAttribute('position', geo.attributes.position);
      rain.setAttribute('aDrop', new THREE.InstancedBufferAttribute(new Float32Array(4), 4));
      rain.setAttribute('aRip', new THREE.InstancedBufferAttribute(new Float32Array(3), 3));
      const owned = [rainMat(U, 8), splashMat(U), new THREE.MeshBasicMaterial({ transparent: true, depthWrite: false }), new THREE.MeshBasicMaterial({ vertexColors: true, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false, toneMapped: false })];
      g.add(new THREE.Mesh(rain, owned[0]), new THREE.Mesh(rain, owned[1]));
      for (const mat of owned.slice(2)) g.add(new THREE.Mesh(geo, mat), new THREE.InstancedMesh(geo, mat, 1));
      if (people) g.add(new THREE.InstancedMesh(people.blobs.geometry, people.blobs.material, 1));
      g.userData.dispose = () => {
        geo.dispose();
        rain.deleteAttribute('position');
        rain.dispose();
        for (const m of owned) m.dispose();
        g.traverse((o) => o instanceof THREE.InstancedMesh && o.dispose());
      };
      return g;
    },
    dispose() {
      M.dispose();
      for (const m of [sea]) m.dispose();
      atlas.dispose();
      signs.dispose();
      field.dispose();
      sky.dispose();
      glow.dispose();
      selection.dispose();
      bloom.dispose();
    },
  };
  return look;
};
