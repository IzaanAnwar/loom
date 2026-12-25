// The town's ground and buildings, after the designer's prototype: the island, roads, plaza and fountain, the
// district pads with their skyline towers, the owner's house, the town hall, the plaza boards, the water tower,
// the workshop yard and memory lane, then lamps and trees. Static parts are baked into one mesh per material, so
// the whole town is a few dozen draws; what changes (lamps, the tank, the boards) keeps its own handle.
import * as THREE from 'three';
import { bake } from '../bake';
import { day, when } from './clock';
import { put, rng, tiled, type TownKit } from './kit';
import { isFree, islandCentreZ, lotsOf, padSize, type TownLayout } from './layout';
import type { DistrictView, PlaqueView, ResidentView } from './types';

const M4 = new THREE.Matrix4();
const Q = new THREE.Quaternion();
const V = new THREE.Vector3();
const S = new THREE.Vector3();

function roundedShape(w: number, d: number, r: number) {
  const s = new THREE.Shape(),
    x = -w / 2,
    y = -d / 2;
  s.moveTo(x + r, y);
  s.lineTo(x + w - r, y);
  s.quadraticCurveTo(x + w, y, x + w, y + r);
  s.lineTo(x + w, y + d - r);
  s.quadraticCurveTo(x + w, y + d, x + w - r, y + d);
  s.lineTo(x + r, y + d);
  s.quadraticCurveTo(x, y + d, x, y + d - r);
  s.lineTo(x, y + r);
  s.quadraticCurveTo(x, y, x + r, y);
  return s;
}

/** A gable roof `h` high over a w x d footprint. */
export function roofGeo(w: number, d: number, h: number, over = 0.35) {
  const s = new THREE.Shape();
  s.moveTo(-d / 2 - over, 0);
  s.lineTo(d / 2 + over, 0);
  s.lineTo(0, h);
  s.closePath();
  return new THREE.ExtrudeGeometry(s, { depth: w + over * 2, bevelEnabled: false }).rotateY(-Math.PI / 2).translate(w / 2 + over, 0, 0);
}

/** A cottage: base, walls, trim and roof, a door and windows on its front (+z), and a chimney. */
export function house(k: TownKit, parent: THREE.Object3D, w: number, d: number, h: number, roof: THREE.Material, o: { winX?: number[]; winY?: number[]; roofH?: number } = {}) {
  const { G, M } = k;
  const g = new THREE.Group();
  parent.add(g);
  put(g, G.box, M.stoneDark, 0, 0.15, 0, w + 0.3, 0.3, d + 0.3);
  put(g, G.box, M.wall, 0, 0.3 + h / 2, 0, w, h, d);
  put(g, G.box, M.trim, 0, 0.3 + h + 0.06, 0, w + 0.12, 0.14, d + 0.12);
  const r = new THREE.Mesh(roofGeo(w, d, o.roofH ?? 2.1), roof);
  r.position.y = 0.3 + h + 0.1;
  r.castShadow = r.receiveShadow = true;
  g.add(r);
  const fz = d / 2 + 0.02;
  put(g, G.box, M.trim, 0, 1.25, fz, 1.25, 1.95, 0.08);
  put(g, G.box, M.door, 0, 1.2, fz + 0.03, 1.0, 1.8, 0.08);
  put(g, G.sphere, M.yellow, 0.33, 1.25, fz + 0.1, 0.09, 0.09, 0.09, 0, false);
  /** Where its windows are, for the panes the homes light. */
  const windows: { x: number; y: number; z: number }[] = [];
  for (const y of o.winY ?? [0.3 + h * 0.58])
    for (const x of o.winX ?? [-w * 0.3, w * 0.3]) {
      put(g, G.box, M.trim, x, y, fz, 1.15, 1.05, 0.08);
      put(g, G.box, M.trim, x, y, fz + 0.07, 0.06, 0.85, 0.04, 0, false);
      put(g, G.box, M.trim, x, y, fz + 0.07, 0.95, 0.06, 0.04, 0, false);
      put(g, G.box, M.woodDark, x, y - 0.6, fz + 0.12, 1.2, 0.12, 0.3);
      for (let i = 0; i < 3; i++) put(g, G.sphere, i % 2 ? M.red : M.yellow, x - 0.35 + i * 0.35, y - 0.48, fz + 0.14, 0.2, 0.18, 0.2, 0, false);
      windows.push({ x, y, z: fz + 0.03 });
    }
  put(g, G.box, M.stoneDark, w * 0.28, 0.3 + h + 1.5, -d * 0.18, 0.55, 1.6, 0.55);
  put(g, G.box, M.dark, w * 0.28, 0.3 + h + 2.33, -d * 0.18, 0.62, 0.1, 0.62);
  return { g, windows, topY: 0.3 + h + 2.4 };
}

/** A canvas-backed board the world redraws (the owner's count, the plaza's last message). */
export interface Board {
  canvas: HTMLCanvasElement;
  texture: THREE.CanvasTexture;
}

function board(w: number, h: number): Board {
  const canvas = document.createElement('canvas');
  canvas.width = w;
  canvas.height = h;
  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  return { canvas, texture };
}

export interface WorldParts {
  group: THREE.Group;
  /** Merged static meshes; their geometry is the world's to free. */
  baked: THREE.Mesh[];
  instanced: THREE.InstancedMesh[];
  pools: THREE.InstancedMesh;
  tank: THREE.Mesh;
  ownerBoard: Board;
  everyone: Board;
  plaqueAtlas: THREE.CanvasTexture | null;
  boardMats: THREE.Material[];
  /** Lamp and light-pool positions, for night lights. */
  lamps: { x: number; z: number }[];
}

/** Builds the static town for `districts`; homes are added separately (`homes.ts`). */
export function buildWorld(k: TownKit, lay: TownLayout, districts: DistrictView[], plaques: PlaqueView[], homesAt: ResidentView[]): WorldParts {
  const { G, M } = k;
  const group = new THREE.Group();
  const stat = new THREE.Group();
  group.add(stat);
  const cz = islandCentreZ(lay);
  // the island: a thick diorama slab, grass on top
  const W = lay.halfW * 2,
    D = lay.halfD * 2;
  const slab = new THREE.ExtrudeGeometry(roundedShape(W, D, 14), { depth: 6, bevelEnabled: true, bevelThickness: 0.6, bevelSize: 0.8, bevelSegments: 3, curveSegments: 16 }).rotateX(-Math.PI / 2).translate(0, -6.6, cz);
  const island = new THREE.Mesh(slab, [M.grass, M.cliff]);
  island.receiveShadow = true;
  group.add(island);
  put(stat, new THREE.ExtrudeGeometry(roundedShape(W - 4, D - 4, 13), { depth: 3, bevelEnabled: false, curveSegments: 16 }).rotateX(-Math.PI / 2).translate(0, -9.2, cz), M.cliffDark, 0, 0, 0, 1, 1, 1, 0, false, false);
  put(stat, G.plane, M.water, 0, -4.2, cz, 1400, 1, 1400, 0, false, true);
  put(stat, new THREE.ShapeGeometry(roundedShape(W + 8, D + 8, 18), 16).rotateX(-Math.PI / 2), M.foam, 0, -4.15, cz, 1, 1, 1, 0, false, false);
  for (const r of lay.roads) road(k, stat, r.x1, r.z1, r.x2, r.z2, r.w);
  put(stat, new THREE.CircleGeometry(11, 64).rotateX(-Math.PI / 2), M.plaza, 0, 0.05, 0, 1, 1, 1, 0, false, true);
  put(stat, new THREE.TorusGeometry(11, 0.18, 6, 64).rotateX(Math.PI / 2), M.curb, 0, 0.06, 0, 1, 1, 1, 0, false, true);
  fountain(k, stat);
  const taken = new Set(homesAt.map((r) => `${r.district}:${Math.round(r.lot!.x * 10)}`));
  for (const d of districts) district(k, stat, d, taken);
  const ownerBoard = board(512, 256);
  const everyone = board(1024, 512);
  const boardMats: THREE.Material[] = [new THREE.MeshBasicMaterial({ map: ownerBoard.texture, toneMapped: false }), new THREE.MeshBasicMaterial({ map: everyone.texture, toneMapped: false })];
  ownerHouse(k, stat, lay, boardMats[0]);
  townHall(k, stat, lay);
  plazaBoards(k, stat, lay, boardMats[1]);
  const tank = waterTower(k, stat, group, lay);
  yard(k, stat, lay);
  const plaqueAtlas = memoryLane(k, stat, lay, plaques);
  if (plaqueAtlas) boardMats.push((stat.getObjectByName('plaques') as THREE.Mesh | undefined)?.material as THREE.Material);
  const lamps = lampPosts(k, stat, lay);
  const pools = new THREE.InstancedMesh(G.plane, M.pool, lamps.length);
  lamps.forEach((l, i) => pools.setMatrixAt(i, M4.compose(V.set(l.x, 0.12, l.z), Q.identity(), S.set(7, 1, 7))));
  pools.visible = false;
  group.add(pools);
  const instanced = trees(k, group, lay);
  instanced.push(pools);
  const baked = bake(stat);
  return { group, baked, instanced, pools, tank, ownerBoard, everyone, plaqueAtlas, boardMats, lamps };
}

function road(k: TownKit, p: THREE.Object3D, x1: number, z1: number, x2: number, z2: number, w: number) {
  const len = Math.hypot(x2 - x1, z2 - z1) + w,
    ang = Math.atan2(x2 - x1, z2 - z1);
  put(p, k.G.box, k.M.curb, (x1 + x2) / 2, 0.03, (z1 + z2) / 2, w + 0.5, 0.06, len + 0.5, ang, false, true);
  put(p, tiled(k.G.box, w / 3, len / 3), k.M.pave, (x1 + x2) / 2, 0.05, (z1 + z2) / 2, w, 0.06, len, ang, false, true);
}

function fountain(k: TownKit, p: THREE.Object3D) {
  const { G, M } = k;
  put(p, G.cyl, M.stone, 0, 0.35, 0, 6.4, 0.6, 6.4);
  put(p, G.cyl, M.water2, 0, 0.62, 0, 5.8, 0.06, 5.8, 0, false, true);
  put(p, G.cyl, M.stone, 0, 1.1, 0, 1.1, 1.6, 1.1);
  put(p, G.cyl, M.stone, 0, 1.9, 0, 2.6, 0.22, 2.6);
  put(p, G.cyl, M.water2, 0, 2.02, 0, 2.3, 0.05, 2.3, 0, false);
  put(p, G.sphere, M.water2, 0, 2.5, 0, 0.5, 0.9, 0.5, 0, false);
}

function district(k: TownKit, parent: THREE.Object3D, d: DistrictView, taken: Set<string>) {
  const { G, M } = k;
  const { w, d: dp } = padSize(d);
  const pad = new THREE.Group();
  pad.position.set(d.x, 0, d.z);
  parent.add(pad);
  const grass = '#' + new THREE.Color('#9BCB6A').lerp(new THREE.Color(d.hue), 0.22).getHexString();
  put(pad, new THREE.ShapeGeometry(roundedShape(w, dp, 2.2), 8).rotateX(-Math.PI / 2), k.tint(grass, 1), 0, 0.04, 0, 1, 1, 1, 0, false, true);
  // hedges on three sides, the front lane open to the town
  put(pad, G.box, M.hedge, 0, 0.4, -dp / 2 + 0.35, w - 1, 0.8, 0.7);
  put(pad, G.box, M.hedge, -w / 2 + 0.35, 0.4, -1.2, 0.7, 0.8, dp - 4.4);
  put(pad, G.box, M.hedge, w / 2 - 0.35, 0.4, -1.2, 0.7, 0.8, dp - 4.4);
  put(pad, G.box, M.curb, 0, 0.05, 8.1, w + 0.4, 0.08, 2.4, 0, false, true);
  put(pad, tiled(G.box, w / 3, 0.6), M.pave, 0, 0.07, 8.1, w, 0.08, 2.1, 0, false, true);
  // a stub from the lane to the avenue or the south street
  const toZ = d.z < 0 ? -d.z : 32 - d.z;
  const stubX = d.z < 0 ? (d.x < 0 ? w / 2 - 3 : -w / 2 + 3) : 0;
  put(pad, tiled(G.box, 0.7, Math.abs(toZ - 8.1) / 3), M.pave, stubX, 0.06, (8.1 + toZ) / 2, 2.2, 0.07, Math.abs(toZ - 8.1), 0, false, true);
  tower(k, parent, d);
  for (const l of lotsOf(d)) if (!taken.has(`${d.id}:${Math.round(l.x * 10)}`)) freeLot(k, parent, l.x, l.z);
}

/** The skyline tower: a floor per item shipped this month (the newest ringed in the district's colour), a crane
 *  with a crate per item in review. */
function tower(k: TownKit, parent: THREE.Object3D, d: DistrictView) {
  const { G, M } = k;
  const { w } = padSize(d),
    side = d.x < 0 ? -1 : 1;
  const g = new THREE.Group();
  g.position.set(d.x + side * (w / 2 - 3.2), 0, d.z - 12.6);
  parent.add(g);
  put(g, G.box, M.stoneDark, 0, 0.2, 0, 6, 0.4, 6);
  put(g, G.box, M.stone, 0, 1.0, 0, 5, 1.6, 5);
  const fh = 0.62;
  const ribbon = k.tint('#' + new THREE.Color(d.hue).lerp(new THREE.Color('#ffffff'), 0.15).getHexString(), 0.5);
  for (let i = 0; i < d.shipped; i++) {
    put(g, G.box, M.tower, 0, 1.8 + i * fh + fh / 2, 0, 4.4, fh - 0.04, 4.4);
    if (i >= d.shipped - d.landed) put(g, G.box, ribbon, 0, 1.8 + i * fh + 0.04, 0, 4.56, 0.1, 4.56, 0, false);
  }
  const top = 1.8 + d.shipped * fh;
  put(g, G.box, M.stoneDark, 0, top + 0.12, 0, 4.8, 0.24, 4.8);
  if (d.review <= 0) return;
  const crane = new THREE.Group();
  crane.position.set(0, top + 0.24, 0);
  g.add(crane);
  put(crane, G.box, M.yellow, -1.4, 2.3, -1.4, 0.32, 4.6, 0.32);
  for (let i = 0; i < 5; i++) put(crane, G.box, M.yellow, -1.4, 0.5 + i * 0.9, -1.4, 0.5, 0.06, 0.5, i * 0.5, false);
  const jib = new THREE.Group();
  jib.position.set(-1.4, 4.6, -1.4);
  jib.rotation.y = side < 0 ? -0.9 : 0.9 + Math.PI;
  crane.add(jib);
  put(jib, G.box, M.yellow, 2.6, 0, 0, 6.6, 0.26, 0.26);
  put(jib, G.box, M.dark, -1.2, -0.15, 0, 1.0, 0.6, 0.6);
  put(jib, G.cyl8, M.dark, 4.6, -1.3, 0, 0.03, 2.6, 0.03, 0, false);
  for (let c = 0; c < d.review; c++) put(jib, G.box, k.tint(c % 2 ? '#4A80DD' : '#E15D6A'), 4.6, -2.8 - c * 0.55, 0, 0.7, 0.5, 0.7);
}

function freeLot(k: TownKit, parent: THREE.Object3D, x: number, z: number) {
  const { G, M } = k;
  const g = new THREE.Group();
  g.position.set(x, 0, z);
  parent.add(g);
  put(g, G.plane, M.dash, 0, 0.09, -0.2, 9, 1, 13, 0, false, false);
  put(g, G.cyl8, M.woodDark, -1.2, 0.7, 1.2, 0.12, 1.4, 0.12);
  put(g, G.cyl8, M.woodDark, 1.2, 0.7, 1.2, 0.12, 1.4, 0.12);
  put(g, G.box, M.freeLot, 0, 1.3, 1.2, 2.8, 1.1, 0.1);
}

function ownerHouse(k: TownKit, p: THREE.Object3D, lay: TownLayout, boardMat: THREE.Material) {
  const { G, M } = k;
  const { x, z } = lay.places.owner;
  put(p, G.box, M.stoneDark, x, 0.45, z + 1, 22, 0.9, 13.5);
  put(p, G.box, M.stone, x, 0.92, z + 1, 21.4, 0.06, 13);
  for (let i = 0; i < 3; i++) put(p, G.box, M.stone, x, 0.15 + i * 0.3, z + 8.1 - i * 0.45, 5, 0.3, 0.9);
  put(p, G.box, M.garden, x, 0.94, z + 5.8, 20, 0.04, 3.2, 0, false, true);
  for (let i = 0; i < 14; i++) {
    const fx = -9 + i * 1.38;
    if (Math.abs(fx) < 2.8) continue;
    put(p, G.sphere, [M.red, M.yellow, M.blossom, M.white][i % 4], x + fx, 1.12, z + 5.7 + (i % 2) * 0.6, 0.45, 0.35, 0.45, 0, false);
    put(p, G.sphere, M.hedge, x + fx, 1.0, z + 5.6 + (i % 2) * 0.6, 0.7, 0.4, 0.7, 0, false);
  }
  const h = house(k, p, 9.5, 6.4, 5.6, M.slate, { winX: [-3.0, 3.0], winY: [1.8, 4.4], roofH: 3.0 });
  h.g.position.set(x, 0.9, z - 1.2);
  // the wall board by the door: how many need you, as loom counts it
  put(p, G.box, M.dark, x + 4.0, 3.3, z + 2.1, 2.9, 1.5, 0.12);
  put(p, G.vplane, boardMat, x + 4.0, 3.3, z + 2.17, 2.7, 1.32, 1, 0, false, false);
  put(p, G.cyl8, M.dark, x + 4.0, 1.8, z + 2.1, 0.1, 1.8, 0.1);
  put(p, G.sphere, M.bulb, x - 1.0, 3.25, z + 2.15, 0.26, 0.26, 0.26, 0, false);
}

export function drawOwnerBoard(b: Board, n: number) {
  const g = b.canvas.getContext('2d')!,
    w = b.canvas.width,
    h = b.canvas.height;
  g.fillStyle = '#16181D';
  g.fillRect(0, 0, w, h);
  g.textBaseline = 'middle';
  g.fillStyle = '#FF9A3D';
  g.font = '800 170px -apple-system, Helvetica';
  g.fillText(String(n), 34, 136);
  const nw = g.measureText(String(n)).width;
  g.fillStyle = '#FFE2C4';
  g.font = '700 70px -apple-system, Helvetica';
  g.fillText('need', 60 + nw, 96);
  g.fillText('you', 60 + nw, 174);
  b.texture.needsUpdate = true;
}

export function drawEveryone(b: Board, msg?: { from: string; text: string; at: string }) {
  const g = b.canvas.getContext('2d')!,
    w = b.canvas.width,
    h = b.canvas.height;
  g.fillStyle = '#0F1A24';
  g.fillRect(0, 0, w, h);
  g.fillStyle = '#5AC8D8';
  g.font = '800 54px -apple-system, Helvetica';
  g.fillText('EVERYONE', 48, 92);
  if (!msg) return void (b.texture.needsUpdate = true);
  g.fillStyle = '#8FA4B3';
  g.font = '600 44px -apple-system, Helvetica';
  g.fillText(`${msg.from} · ${when(msg.at)}`, 340, 92);
  g.fillStyle = '#FFFFFF';
  g.font = '650 58px -apple-system, Helvetica';
  let line = '',
    y = 200;
  for (const word of msg.text.split(' ')) {
    const next = line ? `${line} ${word}` : word;
    if (g.measureText(next).width > w - 96 && line) {
      if (y > h - 60) break;
      g.fillText(line, 48, y);
      line = word;
      y += 74;
    } else line = next;
  }
  if (y <= h - 60) g.fillText(line, 48, y);
  b.texture.needsUpdate = true;
}

function townHall(k: TownKit, p: THREE.Object3D, lay: TownLayout) {
  const { G, M } = k;
  const g = new THREE.Group();
  g.position.set(lay.places.hall.x, 0, lay.places.hall.z);
  g.rotation.y = 0.35;
  p.add(g);
  for (let i = 0; i < 3; i++) put(g, G.box, M.stone, 0, 0.15 + i * 0.3, 0.5 - i * 0.35, 13 - i * 0.6, 0.3, 9.5 - i * 0.7);
  put(g, G.box, M.white, 0, 3.0, -0.6, 10, 4.2, 6);
  put(g, G.box, M.stone, 0, 5.3, 0.1, 11, 0.4, 7.6);
  const ped = new THREE.Shape();
  ped.moveTo(-5.6, 0);
  ped.lineTo(5.6, 0);
  ped.lineTo(0, 1.8);
  ped.closePath();
  put(g, new THREE.ExtrudeGeometry(ped, { depth: 0.5, bevelEnabled: false }), M.stone, 0, 5.5, 3.4);
  put(g, G.box, M.hallBlue, 0, 6.3, -0.6, 9.6, 1.6, 5.4);
  const roof = new THREE.Mesh(roofGeo(10.4, 6.2, 1.6, 0.2), M.roofHall);
  roof.position.set(0, 7.1, -0.6);
  roof.castShadow = true;
  g.add(roof);
  put(g, G.box, M.white, 0, 9.6, -0.6, 2.2, 3.2, 2.2);
  const clock = put(g, G.cyl, M.white, 0, 10.1, 0.52, 1.5, 0.08, 1.5);
  clock.rotation.x = Math.PI / 2;
  put(g, G.cone, M.roofHall, 0, 12.0, -0.6, 2.4, 1.8, 2.4, Math.PI / 8);
  for (let i = 0; i < 6; i++) put(g, G.cyl, M.white, -4.5 + i * 1.8, 3.1, 2.9, 0.55, 4.4, 0.55);
  put(g, G.box, M.door, 0, 2.0, 2.42, 1.6, 2.6, 0.1);
  // a banner per standing law, in the district colours
  ['#4A80DD', '#2FA7A0', '#C9A13B', '#8C67D6'].forEach((c, i) => put(g, G.box, k.tint(c, 0.9), -2.7 + i * 1.8, 3.4, 3.25, 0.95, 2.4, 0.04, 0, true, false));
}

function plazaBoards(k: TownKit, p: THREE.Object3D, lay: TownLayout, everyoneMat: THREE.Material) {
  const { G, M } = k;
  const b = new THREE.Group();
  b.position.set(lay.places.board.x, 0, lay.places.board.z);
  b.rotation.y = 0.35;
  p.add(b);
  for (const sx of [-1.9, 1.9]) put(b, G.box, M.dark, sx, 1.5, 0, 0.18, 3, 0.18);
  put(b, G.box, M.dark, 0, 2.6, 0, 4.4, 2.3, 0.22);
  put(b, G.vplane, everyoneMat, 0, 2.6, 0.12, 4.1, 2.0, 1, 0, false, false);
  const i = new THREE.Group();
  i.position.set(lay.places.ideas.x, 0, lay.places.ideas.z);
  i.rotation.y = -0.35;
  p.add(i);
  for (const sx of [-1.7, 1.7]) put(i, G.box, M.woodDark, sx, 1.4, 0, 0.18, 2.8, 0.18);
  put(i, G.box, M.wood, 0, 2.4, 0, 3.9, 2.2, 0.16);
  put(i, G.box, M.cork, 0, 2.4, 0.06, 3.6, 1.9, 0.08);
  [M.noteA, M.noteB, M.noteC].forEach((m, n) => {
    const note = put(i, G.box, m, -1.1 + n * 1.1, 2.45 + (n % 2) * 0.15, 0.12, 0.85, 0.85, 0.02, 0, false);
    note.rotation.z = (n - 1) * 0.08;
  });
}

function waterTower(k: TownKit, p: THREE.Object3D, live: THREE.Object3D, lay: TownLayout): THREE.Mesh {
  const { G, M } = k;
  const { x, z } = lay.places.waterTower;
  const g = new THREE.Group();
  g.position.set(x, 0, z);
  p.add(g);
  for (const [sx, sz] of [[-1.5, -1.5], [1.5, -1.5], [-1.5, 1.5], [1.5, 1.5]]) put(g, G.cyl8, M.metal, sx * 0.9, 3.4, sz * 0.9, 0.22, 6.8, 0.22);
  for (const y of [2.2, 4.6]) {
    put(g, G.box, M.metal, 0, y, 1.3, 2.8, 0.1, 0.1, 0, false);
    put(g, G.box, M.metal, 0, y, -1.3, 2.8, 0.1, 0.1, 0, false);
    put(g, G.box, M.metal, 1.3, y, 0, 0.1, 0.1, 2.8, 0, false);
    put(g, G.box, M.metal, -1.3, y, 0, 0.1, 0.1, 2.8, 0, false);
  }
  put(g, G.cyl, M.metal, 0, 6.85, 0, 3.6, 0.2, 3.6);
  put(g, new THREE.CylinderGeometry(1.75, 1.75, 4, 28, 1, true), M.glass, 0, 9.0, 0, 1, 1, 1, 0, false, false);
  put(g, G.cone16, M.tankRoof, 0, 11.6, 0, 4.2, 1.3, 4.2);
  for (const y of [7.0, 11.0]) put(g, new THREE.TorusGeometry(1.76, 0.07, 6, 32).rotateX(Math.PI / 2), M.metal, 0, y, 0, 1, 1, 1, 0, false);
  // marks where builders stop (2 GB) and may start (5 GB), on a 0 to 30 GB scale
  for (const [gb, col] of [[2, '#D0473E'], [5, '#F2C14E']] as const) put(g, new THREE.TorusGeometry(1.79, 0.05, 6, 32).rotateX(Math.PI / 2), k.tint(col, 0.4), 0, 7.0 + (gb / 30) * 4, 0, 1, 1, 1, 0, false);
  const water = put(live, G.cyl, M.water2, x, 7.0, z, 3.3, 1, 3.3, 0, false, false);
  return water;
}

/** The tank's water level: free disk on a 0 to 30 GB scale. */
/** The tank at `level` (0 to 1, from `tankLevel`). */
export function setTank(tank: THREE.Mesh, fill: number) {
  const level = fill * 4;
  tank.scale.y = level;
  tank.position.y = 7.0 + level / 2;
}

function yard(k: TownKit, p: THREE.Object3D, lay: TownLayout) {
  const { G, M } = k;
  const { x, z, w, d } = lay.places.yard;
  put(p, G.box, M.sand, x, 0.06, z, w, 0.08, d, 0, false, true);
  for (let i = 0; i <= w; i++) for (const pz of [z - d / 2, z + d / 2]) if (!(Math.abs(x - w / 2 + i - (x - 3)) < 1.6 && pz < z)) put(p, G.box, M.white, x - w / 2 + i, 0.45, pz, 0.12, 0.9, 0.12, 0, true, false);
  for (let i = 1; i < d; i++) for (const px of [x - w / 2, x + w / 2]) put(p, G.box, M.white, px, 0.45, z - d / 2 + i, 0.12, 0.9, 0.12, 0, true, false);
  put(p, G.box, M.white, x, 0.75, z + d / 2, w, 0.08, 0.06, 0, false);
  put(p, G.box, M.white, x - w / 2, 0.75, z, 0.06, 0.08, d, 0, false);
  put(p, G.box, M.white, x + w / 2, 0.75, z, 0.06, 0.08, d, 0, false);
  for (const [dx, dz, c] of [[-2.8, 1.5, '#E15D6A'], [3.0, -1.5, '#4A80DD']] as const) {
    const s = new THREE.Group();
    s.position.set(x + dx, 0, z + dz);
    p.add(s);
    put(s, G.box, k.tint(c), 0, 1.0, 0, 2.6, 2.0, 2.2);
    const r = new THREE.Mesh(roofGeo(2.6, 2.2, 0.9), M.white);
    r.position.y = 2.0;
    r.castShadow = true;
    s.add(r);
    put(s, G.box, M.dark, 0, 0.8, 1.11, 0.9, 1.4, 0.05);
    put(s, G.cyl8, M.white, 1.1, 3.4, 0.8, 0.06, 2.6, 0.06);
    put(s, G.box, k.tint(c), 1.55, 4.3, 0.8, 0.9, 0.55, 0.03);
  }
  for (const [cx, czz] of [[-5, -5], [5.5, 5], [-4.5, 5.5], [0.5, 4.5]]) {
    put(p, G.cone, M.cone, x + cx, 0.45, z + czz, 0.5, 0.8, 0.5);
    put(p, G.cyl, M.white, x + cx, 0.5, z + czz, 0.38, 0.1, 0.38, 0, false);
  }
}

const PLAQUE_W = 512,
  PLAQUE_H = 320,
  ATLAS_COLS = 4;

/** Memory lane: a plaque per retired resident, its text drawn once into one shared atlas. */
function memoryLane(k: TownKit, p: THREE.Object3D, lay: TownLayout, plaques: PlaqueView[]): THREE.CanvasTexture | null {
  const { G, M } = k;
  const z = lay.places.memory.z;
  put(p, G.box, M.curb, 0, 0.04, z + 1.6, 66, 0.07, 3.6, 0, false, true);
  put(p, tiled(G.box, 18, 1.2), M.pave, 0, 0.06, z + 1.6, 65.4, 0.07, 3.2, 0, false, true);
  for (let i = 0; i < 9; i++) blossomTree(k, p, -24 + i * 6, z - 3.2 - (i % 2) * 0.8, 1 + (i % 3) * 0.12);
  if (!plaques.length) return null;
  const rows = Math.ceil(plaques.length / ATLAS_COLS);
  const canvas = document.createElement('canvas');
  canvas.width = PLAQUE_W * ATLAS_COLS;
  canvas.height = PLAQUE_H * rows;
  const c = canvas.getContext('2d')!;
  const faces: THREE.BufferGeometry[] = [];
  plaques.forEach((pl, i) => {
    const ox = (i % ATLAS_COLS) * PLAQUE_W,
      oy = Math.floor(i / ATLAS_COLS) * PLAQUE_H;
    const gr = c.createLinearGradient(0, oy, 0, oy + PLAQUE_H);
    gr.addColorStop(0, '#8C8478');
    gr.addColorStop(1, '#6E675D');
    c.fillStyle = gr;
    c.fillRect(ox, oy, PLAQUE_W, PLAQUE_H);
    c.strokeStyle = 'rgba(255,240,200,0.55)';
    c.lineWidth = 6;
    c.strokeRect(ox + 14, oy + 14, PLAQUE_W - 28, PLAQUE_H - 28);
    c.fillStyle = '#FFF4DA';
    c.textAlign = 'center';
    c.font = '800 84px Georgia, serif';
    c.fillText(pl.name, ox + PLAQUE_W / 2, oy + 118);
    c.font = '600 34px Georgia, serif';
    c.fillStyle = '#F2E6C9';
    c.fillText(`${pl.role}${pl.of ? ` · ${pl.of}` : ''}`, ox + PLAQUE_W / 2, oy + 170);
    c.font = '500 30px Georgia, serif';
    c.fillText(`${day(pl.from)} – ${day(pl.to)}`, ox + PLAQUE_W / 2, oy + 214);
    c.font = 'italic 500 28px Georgia, serif';
    c.fillText(pl.built.length > 28 ? `${pl.built.slice(0, 27)}…` : pl.built, ox + PLAQUE_W / 2, oy + 262);
    const px = -15 + i * 6;
    const g = new THREE.Group();
    g.position.set(px, 0, z - 0.4);
    p.add(g);
    put(g, G.box, M.stoneDark, 0, 0.25, 0, 2.4, 0.5, 1.4);
    const slab = put(g, G.box, M.stoneDark, 0, 1.35, 0.1, 2.3, 1.45, 0.25);
    slab.rotation.x = -0.18;
    put(g, G.sphere, M.blossom, -1.0, 0.65, -0.3, 0.6, 0.4, 0.6, 0, false);
    put(g, G.cyl8, M.white, 1.05, 0.62, 0.55, 0.12, 0.25, 0.12, 0, false);
    put(g, G.sphere, M.bulb, 1.05, 0.82, 0.55, 0.09, 0.14, 0.09, 0, false);
    // the face: a quad cut from the atlas, laid on the slab
    const face = new THREE.PlaneGeometry(2.2, 1.35);
    const uv = face.attributes.uv as THREE.BufferAttribute;
    for (let v = 0; v < uv.count; v++) uv.setXY(v, (ox + uv.getX(v) * PLAQUE_W) / canvas.width, 1 - (oy + (1 - uv.getY(v)) * PLAQUE_H) / canvas.height);
    face.applyMatrix4(new THREE.Matrix4().makeRotationX(-0.18).setPosition(px, 1.35, z - 0.4 + 0.1 + 0.13));
    faces.push(face);
  });
  const atlas = new THREE.CanvasTexture(canvas);
  atlas.colorSpace = THREE.SRGBColorSpace;
  const mesh = new THREE.Mesh(faces.length === 1 ? faces[0] : mergeFaces(faces), new THREE.MeshStandardMaterial({ map: atlas, roughness: 0.7 }));
  mesh.name = 'plaques';
  p.add(mesh);
  return atlas;
}

function mergeFaces(faces: THREE.BufferGeometry[]) {
  const g = new THREE.BufferGeometry();
  const pos: number[] = [],
    nor: number[] = [],
    uvs: number[] = [],
    idx: number[] = [];
  let base = 0;
  for (const f of faces) {
    pos.push(...(f.attributes.position.array as Float32Array));
    nor.push(...(f.attributes.normal.array as Float32Array));
    uvs.push(...(f.attributes.uv.array as Float32Array));
    for (const i of f.index!.array as Uint16Array) idx.push(i + base);
    base += f.attributes.position.count;
    f.dispose();
  }
  g.setAttribute('position', new THREE.Float32BufferAttribute(pos, 3));
  g.setAttribute('normal', new THREE.Float32BufferAttribute(nor, 3));
  g.setAttribute('uv', new THREE.Float32BufferAttribute(uvs, 2));
  g.setIndex(idx);
  return g;
}

function blossomTree(k: TownKit, p: THREE.Object3D, x: number, z: number, s: number) {
  put(p, k.G.cyl8, k.M.trunk, x, 1.2 * s, z, 0.32 * s, 2.4 * s, 0.32 * s);
  for (const [dx, dy, dz, r] of [[0, 3.0, 0, 1.7], [0.8, 2.6, 0.3, 1.1], [-0.8, 2.7, -0.2, 1.2], [0.1, 3.6, 0.1, 1.1]]) put(p, k.G.ico, k.M.blossom, x + dx * s, dy * s, z + dz * s, r * s, r * 0.85 * s, r * s);
}

function lampPosts(k: TownKit, p: THREE.Object3D, lay: TownLayout): { x: number; z: number }[] {
  const { G, M } = k;
  const spots: [number, number][] = [];
  const reach = lay.halfW - 12;
  for (let x = -reach; x <= reach; x += 12.5) if (Math.abs(x) > 12) spots.push([x, -3.3], [x + 6, 3.3]);
  for (let z = -22; z <= lay.southStreet - 2; z += 11) if (Math.abs(z) > 12) spots.push([-3.3, z], [3.3, z + 5]);
  for (let x = -reach + 5; x <= reach - 5; x += 15) spots.push([x, lay.southStreet + 2.6]);
  for (const [x, z] of spots) {
    put(p, G.cyl8, M.dark, x, 1.7, z, 0.12, 3.4, 0.12);
    put(p, G.cyl8, M.dark, x, 0.12, z, 0.35, 0.24, 0.35);
    put(p, G.ico, M.bulb, x, 3.55, z, 0.42, 0.42, 0.42, 0, false);
    put(p, G.cone16, M.dark, x, 3.85, z, 0.62, 0.3, 0.62);
  }
  return spots.map(([x, z]) => ({ x, z }));
}

/** Trees fill the island where nothing stands: four instanced draws for every tree in town. */
function trees(k: TownKit, parent: THREE.Object3D, lay: TownLayout): THREE.InstancedMesh[] {
  const { G, M } = k;
  const r = rng(77),
    list: { x: number; z: number; s: number; pine: boolean; c: number }[] = [];
  const cz = islandCentreZ(lay);
  const want = Math.round((lay.halfW * lay.halfD) / 17);
  for (let i = 0; i < want * 14 && list.length < want; i++) {
    const x = (r() - 0.5) * (lay.halfW * 2 - 8),
      z = cz + (r() - 0.5) * (lay.halfD * 2 - 8);
    const ex = Math.abs(x) / lay.halfW,
      ez = Math.abs(z - cz) / lay.halfD;
    if (ex > 0.95 || ez > 0.94 || (ex > 0.85 && ez > 0.8)) continue;
    if (!isFree(lay.taken, x, z) || list.some((t) => Math.hypot(t.x - x, t.z - z) < 2.6)) continue;
    list.push({ x, z, s: 0.75 + r() * 0.55, pine: r() < 0.35, c: r() });
  }
  const n = list.length;
  const pines = list.filter((t) => t.pine),
    leafy = list.filter((t) => !t.pine);
  // each kind holds only its own trees: an instance draws its triangles even when scaled to nothing
  const trunk = new THREE.InstancedMesh(G.cyl8, M.trunk, n),
    crown = new THREE.InstancedMesh(G.ico, M.leaf, Math.max(1, leafy.length)),
    crown2 = new THREE.InstancedMesh(G.ico, M.leafDark, Math.max(1, leafy.length)),
    pine = new THREE.InstancedMesh(G.cone, M.pine, Math.max(1, pines.length)),
    blobs = new THREE.InstancedMesh(G.plane, M.blob, n);
  crown.count = crown2.count = leafy.length;
  pine.count = pines.length;
  list.forEach((t, i) => {
    const s = t.s;
    trunk.setMatrixAt(i, M4.compose(V.set(t.x, 0.9 * s, t.z), Q.identity(), S.set(0.36 * s, 1.8 * s, 0.36 * s)));
    blobs.setMatrixAt(i, M4.compose(V.set(t.x, 0.03, t.z), Q.identity(), S.set(3.2 * s, 1, 3.2 * s)));
  });
  pines.forEach((t, i) => pine.setMatrixAt(i, M4.compose(V.set(t.x, 3.0 * t.s, t.z), Q.identity(), S.set(2.4 * t.s, 4.2 * t.s, 2.4 * t.s))));
  leafy.forEach((t, i) => {
    const s = t.s;
    crown.setMatrixAt(i, M4.compose(V.set(t.x, 2.7 * s, t.z), Q.identity(), S.set(2.6 * s, 2.4 * s, 2.6 * s)));
    crown2.setMatrixAt(i, M4.compose(V.set(t.x + 0.5 * s, 3.5 * s, t.z - 0.3 * s), Q.setFromAxisAngle(V.set(0, 1, 0), t.c * 3), S.set(1.6 * s, 1.5 * s, 1.6 * s)));
  });
  for (const im of [trunk, crown, crown2, pine]) {
    im.castShadow = im.receiveShadow = true;
    parent.add(im);
  }
  parent.add(blobs);
  return [trunk, crown, crown2, pine, blobs];
}

/** Frees what `buildWorld` made. */
export function disposeWorld(w: WorldParts) {
  for (const m of w.baked) m.geometry.dispose();
  for (const im of w.instanced) im.dispose();
  w.group.traverse((o) => {
    if (o instanceof THREE.Mesh && !w.baked.includes(o) && !(o instanceof THREE.InstancedMesh) && o.geometry.type === 'ExtrudeGeometry') o.geometry.dispose();
  });
  for (const m of w.boardMats) m?.dispose();
  w.ownerBoard.texture.dispose();
  w.everyone.texture.dispose();
  w.plaqueAtlas?.dispose();
}
