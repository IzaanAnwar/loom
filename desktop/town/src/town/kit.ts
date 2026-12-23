// The town's textures, materials and shared shapes, made in code (no image files), after the designer's
// prototype. One kit per page; `disposeTownKit` frees it.
import * as THREE from 'three';

type Draw = (g: CanvasRenderingContext2D, w: number, h: number) => void;

function canvasTex(w: number, h: number, draw: Draw, repeat?: [number, number]): THREE.CanvasTexture {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  draw(c.getContext('2d')!, w, h);
  const t = new THREE.CanvasTexture(c);
  t.colorSpace = THREE.SRGBColorSpace;
  t.anisotropy = 8;
  if (repeat) {
    t.wrapS = t.wrapT = THREE.RepeatWrapping;
    t.repeat.set(repeat[0], repeat[1]);
  }
  return t;
}

/** A seeded random stream, so every page draws the same town. */
export const rng = (seed: number) => () => (seed = (seed * 16807) % 2147483647) / 2147483647;

export function roundRect(g: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  g.beginPath();
  g.moveTo(x + r, y);
  g.arcTo(x + w, y, x + w, y + h, r);
  g.arcTo(x + w, y + h, x, y + h, r);
  g.arcTo(x, y + h, x, y, r);
  g.arcTo(x, y, x + w, y, r);
  g.closePath();
}

function makeTextures() {
  const grass = canvasTex(512, 512, (g, w, h) => {
    g.fillStyle = '#86C057';
    g.fillRect(0, 0, w, h);
    const r = rng(5);
    for (let i = 0; i < 2600; i++) {
      const s = 1 + r() * 3;
      g.fillStyle = r() < 0.5 ? 'rgba(70,120,40,0.10)' : 'rgba(220,240,160,0.10)';
      g.fillRect(r() * w, r() * h, s, s * 2);
    }
  }, [10, 10]);
  const pave = canvasTex(256, 256, (g, w, h) => {
    g.fillStyle = '#CDBFA8';
    g.fillRect(0, 0, w, h);
    const r = rng(11),
      rows = 8,
      ph = h / rows;
    for (let y = 0; y < rows; y++) {
      let x = (y % 2) * -24;
      while (x < w) {
        const len = 40 + r() * 14;
        g.fillStyle = `hsl(${32 + r() * 6}, ${16 + r() * 8}%, ${76 + r() * 7}%)`;
        g.fillRect(x + 1.5, y * ph + 1.5, len - 3, ph - 3);
        x += len;
      }
    }
  });
  pave.wrapS = pave.wrapT = THREE.RepeatWrapping;
  const plaza = canvasTex(1024, 1024, (g, w) => {
    g.fillStyle = '#E9E0CF';
    g.fillRect(0, 0, w, w);
    const c = w / 2,
      r = rng(17);
    for (let ring = 1; ring < 13; ring++) {
      const rad = ring * 40,
        n = Math.floor(ring * 9);
      for (let i = 0; i < n; i++) {
        const a0 = (i / n) * Math.PI * 2,
          a1 = ((i + 1) / n) * Math.PI * 2;
        g.beginPath();
        g.arc(c, c, rad + 18, a0 + 0.01, a1 - 0.01);
        g.arc(c, c, rad - 18, a1 - 0.01, a0 + 0.01, true);
        g.closePath();
        g.fillStyle = ring % 4 === 0 ? `hsl(18, 34%, ${70 + r() * 6}%)` : `hsl(${36 + r() * 6}, ${20 + r() * 6}%, ${84 + r() * 6}%)`;
        g.fill();
      }
    }
  });
  const sand = canvasTex(256, 256, (g, w, h) => {
    g.fillStyle = '#E8D2A4';
    g.fillRect(0, 0, w, h);
    const r = rng(23);
    for (let i = 0; i < 1400; i++) {
      g.fillStyle = r() < 0.5 ? 'rgba(150,110,60,0.12)' : 'rgba(255,250,230,0.25)';
      g.fillRect(r() * w, r() * h, 2, 2);
    }
  }, [4, 4]);
  const towerDay = canvasTex(128, 64, (g, w, h) => {
    g.fillStyle = '#E7EBF0';
    g.fillRect(0, 0, w, h);
    g.fillStyle = '#7FA3C2';
    for (let i = 0; i < 6; i++) g.fillRect(6 + i * 20.5, 14, 15, 34);
    g.fillStyle = 'rgba(255,255,255,0.6)';
    for (let i = 0; i < 6; i++) g.fillRect(8 + i * 20.5, 16, 4, 30);
    g.fillStyle = '#C9D1DB';
    g.fillRect(0, 0, w, 6);
  }, [3, 1]);
  const towerNight = canvasTex(128, 64, (g, w, h) => {
    g.fillStyle = '#3A4252';
    g.fillRect(0, 0, w, h);
    const r = rng(31);
    for (let i = 0; i < 6; i++) {
      g.fillStyle = r() < 0.6 ? '#FFD08A' : '#2A3140';
      g.fillRect(6 + i * 20.5, 14, 15, 34);
    }
    g.fillStyle = '#2B313D';
    g.fillRect(0, 0, w, 6);
  }, [3, 1]);
  const radial = (stops: [number, string][]) =>
    canvasTex(128, 128, (g, w, h) => {
      const gr = g.createRadialGradient(w / 2, h / 2, 0, w / 2, h / 2, w / 2);
      for (const [at, c] of stops) gr.addColorStop(at, c);
      g.fillStyle = gr;
      g.fillRect(0, 0, w, h);
    });
  const blob = radial([[0, 'rgba(0,0,0,0.5)'], [0.6, 'rgba(0,0,0,0.18)'], [1, 'rgba(0,0,0,0)']]);
  const pool = radial([[0, 'rgba(255,200,130,0.9)'], [0.45, 'rgba(255,170,90,0.3)'], [1, 'rgba(255,160,80,0)']]);
  const dash = canvasTex(256, 256, (g, w, h) => {
    roundRect(g, 10, 10, w - 20, h - 20, 40);
    g.lineWidth = 10;
    g.strokeStyle = '#fff';
    g.setLineDash([28, 18]);
    g.stroke();
  });
  const freeLot = canvasTex(256, 128, (c, w, h) => {
    c.fillStyle = '#F4EAD5';
    c.fillRect(0, 0, w, h);
    c.strokeStyle = '#B9875A';
    c.lineWidth = 10;
    c.strokeRect(5, 5, w - 10, h - 10);
    c.fillStyle = '#5A3E28';
    c.font = '800 50px -apple-system, Helvetica';
    c.textAlign = 'center';
    c.textBaseline = 'middle';
    c.fillText('free lot', w / 2, h / 2 + 2);
  });
  return { grass, pave, plaza, sand, towerDay, towerNight, blob, pool, dash, freeLot };
}

const std = (color: THREE.ColorRepresentation, o: THREE.MeshStandardMaterialParameters = {}) => new THREE.MeshStandardMaterial({ color, roughness: 0.75, ...o });

function makeMaterials(T: ReturnType<typeof makeTextures>) {
  return {
    grass: std('#ffffff', { map: T.grass, roughness: 0.95 }),
    cliff: std('#C29467', { roughness: 0.95 }),
    cliffDark: std('#9A7350', { roughness: 1 }),
    water: std('#78C4D4', { roughness: 0.12, metalness: 0.05 }),
    foam: new THREE.MeshBasicMaterial({ color: '#E8F8FA', transparent: true, opacity: 0.55, depthWrite: false }),
    pave: std('#ffffff', { map: T.pave, roughness: 0.9 }),
    curb: std('#B3A68F', { roughness: 0.9 }),
    plaza: std('#ffffff', { map: T.plaza, roughness: 0.9 }),
    sand: std('#ffffff', { map: T.sand, roughness: 1 }),
    wall: std('#F4ECDD'),
    trim: std('#FFFFFF', { roughness: 0.6 }),
    wood: std('#B9875A', { roughness: 0.7 }),
    woodDark: std('#7A5233'),
    plank: std('#D8B489', { roughness: 0.8 }),
    stone: std('#E9E4DA', { roughness: 0.85 }),
    stoneDark: std('#BDB5A6'),
    slate: std('#4C5566', { roughness: 0.6 }),
    door: std('#8A5A3A'),
    hedge: std('#4F8F4A', { roughness: 0.95, flatShading: true }),
    leaf: std('#6FAE58', { flatShading: true, roughness: 0.9 }),
    leafDark: std('#4C8A45', { flatShading: true, roughness: 0.9 }),
    blossom: std('#F4B6C8', { flatShading: true, roughness: 0.9 }),
    trunk: std('#8A6242'),
    pine: std('#3F7D52', { flatShading: true, roughness: 0.9 }),
    metal: std('#8A8F98', { roughness: 0.35, metalness: 0.6 }),
    dark: std('#2A2D33', { roughness: 0.45 }),
    white: std('#F7F5F0', { roughness: 0.6 }),
    yellow: std('#F2C14E', { roughness: 0.5 }),
    red: std('#D2473E', { roughness: 0.5 }),
    cone: std('#F07A2E', { roughness: 0.6 }),
    fabric: std('#3F4553', { roughness: 0.9 }),
    pot: std('#D98F6C', { roughness: 0.8 }),
    cork: std('#C79A62', { roughness: 1 }),
    roofHall: std('#7C8DA6', { roughness: 0.6 }),
    hallBlue: std('#B9C2CC', { roughness: 0.5 }),
    tankRoof: std('#B04A3E', { roughness: 0.5 }),
    noteA: std('#FFF1B8'),
    noteB: std('#C8F0D8'),
    noteC: std('#FFD6E0'),
    garden: std('#A6D47E', { roughness: 1 }),
    tower: std('#ffffff', { map: T.towerDay, roughness: 0.5 }),
    /** Bulbs and lamps: dark by day, lit at night (the world switches the emissive). */
    bulb: std('#F4EFE2', { roughness: 0.3, emissive: '#FFC680', emissiveIntensity: 0 }),
    water2: std('#5FB7D0', { roughness: 0.05, metalness: 0.1, transparent: true, opacity: 0.92 }),
    glass: std('#CFE6F2', { roughness: 0.05, metalness: 0.2, transparent: true, opacity: 0.35, depthWrite: false }),
    pool: new THREE.MeshBasicMaterial({ map: T.pool, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending, toneMapped: false }),
    blob: new THREE.MeshBasicMaterial({ map: T.blob, transparent: true, depthWrite: false }),
    dash: new THREE.MeshBasicMaterial({ map: T.dash, transparent: true, depthWrite: false, toneMapped: false, opacity: 0.45 }),
    freeLot: std('#ffffff', { map: T.freeLot, roughness: 0.8 }),
    cloud: std('#FFFFFF', { roughness: 1, flatShading: true }),
    stormCloud: std('#454B56', { roughness: 1, flatShading: true }),
    rain: new THREE.MeshBasicMaterial({ color: '#DCE8F2', transparent: true, opacity: 0.4, depthWrite: false }),
    /** Window panes and screens: one colour per instance, unlit so a lit window reads at any distance. */
    pane: new THREE.MeshBasicMaterial({ color: '#ffffff', toneMapped: false }),
    ring: new THREE.MeshBasicMaterial({ color: '#ffffff', toneMapped: false }),
  };
}

function makeShapes() {
  return {
    box: new THREE.BoxGeometry(1, 1, 1),
    // low-poly on purpose: the whole town's triangles stay within budget at 200 residents
    cyl: new THREE.CylinderGeometry(0.5, 0.5, 1, 14),
    cyl8: new THREE.CylinderGeometry(0.5, 0.5, 1, 8),
    plane: new THREE.PlaneGeometry(1, 1).rotateX(-Math.PI / 2),
    vplane: new THREE.PlaneGeometry(1, 1),
    sphere: new THREE.SphereGeometry(0.5, 10, 7),
    ico: new THREE.IcosahedronGeometry(0.5, 1),
    cone: new THREE.ConeGeometry(0.5, 1, 8),
    cone16: new THREE.ConeGeometry(0.5, 1, 16),
  };
}

export function makeTownKit() {
  const T = makeTextures();
  const M = makeMaterials(T);
  const G = makeShapes();
  /** A material per roof colour, shared by every home of that colour. */
  const roofs = new Map<string, THREE.MeshStandardMaterial>();
  const roof = (hue: string) => {
    let m = roofs.get(hue);
    if (!m) roofs.set(hue, (m = std(new THREE.Color(hue).lerp(new THREE.Color('#6b4a3a'), 0.12), { roughness: 0.6 })));
    return m;
  };
  /** A flat tint per colour (district pads, mailboxes, banners, crates), shared. */
  const tints = new Map<string, THREE.MeshStandardMaterial>();
  const tint = (hex: string, roughness = 0.75) => {
    let m = tints.get(hex);
    if (!m) tints.set(hex, (m = std(hex, { roughness })));
    return m;
  };
  return { T, M, G, roof, tint, roofs, tints };
}

export type TownKit = ReturnType<typeof makeTownKit>;

export function disposeTownKit(k: TownKit) {
  for (const m of [...Object.values(k.M), ...k.roofs.values(), ...k.tints.values()]) m.dispose();
  for (const g of Object.values(k.G)) g.dispose();
  for (const t of Object.values(k.T)) t.dispose();
}

/** A mesh at a place, scale and turn; shadows on unless said otherwise. */
export function put(
  parent: THREE.Object3D,
  geo: THREE.BufferGeometry,
  mat: THREE.Material,
  x: number, y: number, z: number,
  sx = 1, sy = 1, sz = 1,
  ry = 0, cast = true, receive = true,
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

/** A copy of `geo` with its texture coordinates scaled, so one tiling material covers any size. */
export function tiled(geo: THREE.BufferGeometry, su: number, sv: number): THREE.BufferGeometry {
  const g = geo.clone();
  const uv = g.attributes.uv as THREE.BufferAttribute;
  for (let i = 0; i < uv.count; i++) uv.setXY(i, uv.getX(i) * su, uv.getY(i) * sv);
  return g;
}
