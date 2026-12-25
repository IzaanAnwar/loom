// Shared materials and geometries: every character, desk and plant draws from these, so the office has
// one set per page however many roommates it holds.
import * as THREE from 'three';
import type { Textures } from './textures';

const std = (color: string, roughness: number, extra: THREE.MeshStandardMaterialParameters = {}) =>
  new THREE.MeshStandardMaterial({ color, roughness, ...extra });
const basic = (p: THREE.MeshBasicMaterialParameters) => new THREE.MeshBasicMaterial({ toneMapped: false, ...p });

export function makeMaterials(t: Textures) {
  return {
    wood: std('#D9B68C', 0.55),
    white: std('#EFEBE4', 0.6),
    fabric: std('#3F4553', 0.85),
    metal: std('#8A8F98', 0.35, { metalness: 0.6 }),
    dark: std('#23262C', 0.4),
    keyboard: std('#D8D8DC', 0.5),
    wall: std('#EBE1D2', 0.9),
    wallTrim: std('#D9CBB5', 0.8),
    officeFloor: std('#E9E1D3', 0.95),
    queueMat: std('#C9B9A4', 1),
    floor: new THREE.MeshStandardMaterial({ map: t.floor, roughness: 0.72 }),
    rug: new THREE.MeshStandardMaterial({ map: t.rug, transparent: true, roughness: 1, depthWrite: false }),
    pot: std('#D98F6C', 0.8),
    potWhite: std('#F2EEE8', 0.7),
    leaf: std('#5E9E57', 0.8, { flatShading: true }),
    leafDark: std('#3F7D47', 0.8, { flatShading: true }),
    glass: std('#A9CCE0', 0.05, { metalness: 0.2, transparent: true, opacity: 0.32, depthWrite: false }),
    screen: basic({ color: '#ffffff', map: t.code }),
    ownerScreen: basic({ color: new THREE.Color(0.4, 1.6, 1.9), map: t.code }),
    board: basic({ map: t.board }),
    pool: basic({ map: t.pool, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending }),
    steam: new THREE.MeshBasicMaterial({ color: '#FFFFFF', transparent: true, opacity: 0.5, depthWrite: false }),
    sofa: std('#7C8DA6', 0.9),
    cushion: std('#E9C46A', 0.9),
    shelf: std('#B88A5E', 0.7),
    roundRug: std('#C9B79C', 1),
    trail: new THREE.MeshBasicMaterial({ color: '#ffffff', transparent: true, opacity: 0.85, depthWrite: false }),
    sky: basic({ color: '#CFE6FF' }),
    bulb: basic({ color: '#ffffff' }),
    led: basic({ color: new THREE.Color(0.2, 2.2, 1.2) }),
    shade: std('#2E3440', 0.5, { side: THREE.DoubleSide }),
    blob: new THREE.MeshBasicMaterial({ map: t.blob, transparent: true, depthWrite: false }),
    accentRing: basic({ map: t.ring, color: '#0A84FF', transparent: true, depthWrite: false }),
    envelope: std('#FFFFFF', 0.4, { emissive: '#ffffff', emissiveIntensity: 0.15 }),
    envelopeOwner: std('#F0A35E', 0.4, { emissive: '#F08A2E', emissiveIntensity: 0.6 }),
    ring: basic({ color: '#5AC8D8', transparent: true, depthWrite: false, side: THREE.DoubleSide }),
    machine: std('#3A3D44', 0.35, { metalness: 0.3 }),
    mug: std('#FFFFFF', 0.3),
    book: ['#C25AA0', '#4A80DD', '#5FAE4E', '#E15D6A', '#2E3440', '#F2C14E'].map((c) => std(c, 0.7)),
    sign: new THREE.MeshStandardMaterial({ map: t.sign, roughness: 0.6 }),
    art: t.art.map((map) => new THREE.MeshStandardMaterial({ map, roughness: 0.8 })),
    frame: std('#2E3440', 0.5),
    hammer: std('#8A5A3A', 0.6),
    steel: std('#B9BEC6', 0.25, { metalness: 0.8 }),
    gold: std('#D9A441', 0.3, { metalness: 0.7 }),
    lens: std('#CFE9FF', 0.05, { transparent: true, opacity: 0.5 }),
    tablet: std('#2A2D33', 0.3),
    tabletScreen: basic({ color: '#9FD8F0' }),
  };
}

export type Materials = ReturnType<typeof makeMaterials>;

export function makeGeometries() {
  return {
    box: new THREE.BoxGeometry(1, 1, 1),
    cyl: new THREE.CylinderGeometry(0.5, 0.5, 1, 18),
    plane: new THREE.PlaneGeometry(1, 1).rotateX(-Math.PI / 2),
    vplane: new THREE.PlaneGeometry(1, 1),
    sphere: new THREE.SphereGeometry(0.5, 16, 12),
    cone: new THREE.ConeGeometry(0.5, 1, 18, 1, true),
    leaf: new THREE.IcosahedronGeometry(0.5, 0),
    dot: new THREE.CircleGeometry(0.07, 10).rotateX(-Math.PI / 2),
  };
}

export type Geometries = ReturnType<typeof makeGeometries>;

export interface Kit {
  M: Materials;
  G: Geometries;
  T: Textures;
}

/** A mesh placed, scaled and turned in one call. */
export function addMesh(
  parent: THREE.Object3D,
  geo: THREE.BufferGeometry,
  mat: THREE.Material,
  x: number,
  y: number,
  z: number,
  sx = 1,
  sy = 1,
  sz = 1,
  ry = 0,
  cast = true,
  receive = true,
): THREE.Mesh {
  const m = new THREE.Mesh(geo, mat);
  m.position.set(x, y, z);
  m.scale.set(sx, sy, sz);
  m.rotation.y = ry;
  m.castShadow = cast;
  m.receiveShadow = receive;
  parent.add(m);
  return m;
}

/** Frees a kit's GPU memory when the office closes. */
export function disposeKit(kit: Kit) {
  const mats = Object.values(kit.M).flat() as THREE.Material[];
  for (const m of mats) m.dispose();
  for (const g of Object.values(kit.G)) g.dispose();
  for (const t of (Object.values(kit.T) as unknown[]).flat()) if (t instanceof THREE.Texture) t.dispose();
}
