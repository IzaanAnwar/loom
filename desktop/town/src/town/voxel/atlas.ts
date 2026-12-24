// The block look's one atlas: every surface texture, painted in code at 16×16 from the palette below, into 32 px
// cells with an 8 px wrapped gutter so mipmaps never bleed between tiles. Tiles are addressed by name; where a
// tile sits is fixed by the list order, so meshes can be built (and tested) without painting anything.
import * as THREE from 'three';

/** Warm meadow by day, ink-blue by night. Every tile picks from these and nothing else. */
export const PAL = {
  grass: ['#93C46B', '#86B95F', '#A0CD76', '#77AB55', '#B8DC8C'],
  turf: ['#E9F2DA', '#DCE8C8', '#F3F8EA', '#D2E0BC'],
  dirt: ['#9A6A47', '#8A5C3D', '#A97852', '#7B5034'],
  stone: ['#A39C92', '#928B82', '#B4ADA2', '#857E76'],
  sand: ['#EAD3A0', '#DEC48C', '#F2DFB4', '#D3B67C'],
  cobble: ['#CDBB99', '#BDA984', '#DCCBA8', '#A8946F'],
  plaza: ['#EEE4CF', '#E3D7BE', '#F6EEDC', '#D6C8AC'],
  plank: ['#CF9C63', '#BE8A52', '#DDAD72', '#93663C'],
  darkwood: ['#7A5235', '#694530', '#8A603F', '#523523'],
  bark: ['#7C5638', '#6A472D', '#8C6443', '#563A25'],
  leaf: ['#78B653', '#679F47', '#8CC663', '#527F3B', '#A6D478'],
  pine: ['#4A8A5E', '#3E7952', '#5A9C6D', '#2F6045'],
  blossom: ['#F4AFC4', '#EA97B1', '#FBCADA', '#DC7F9F'],
  plaster: ['#F4EAD6', '#EADDC4', '#FBF3E4', '#E0D0B4'],
  brick: ['#E2DACB', '#D3C9B6', '#ECE6DA', '#B8AC98'],
  roof: ['#F2F2F2', '#DADADA', '#C4C4C4', '#FFFFFF'],
  water: ['#47A9CB', '#3B98BC', '#5DBCD9', '#8FD6EA'],
  glass: ['#CFEAF3', '#AED7E8', '#E9F7FB'],
  metal: ['#9AA0A8', '#878D95', '#B0B6BD', '#6F757D'],
  iron: ['#3B3E46', '#33363D', '#474B54', '#2A2C32'],
  cloth: ['#FFFFFF', '#F0F0F0', '#E2E2E2'],
  red: '#D9534A',
  orange: '#F08A2E',
  yellow: '#F2C14E',
};

export const N = 8;
const CELL = 32,
  T = 16,
  G = 8;

type Put = (x: number, y: number, c: string | undefined) => void;
type Rand = () => number;
type Painter = (put: Put, r: Rand) => void;

const rng = (seed: number): Rand => () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const pick = (r: Rand, list: string[], w?: number[]) => {
  if (!w) return list[Math.floor(r() * list.length) % list.length];
  let x = r() * w.reduce((a, b) => a + b, 0);
  for (let i = 0; i < list.length; i++) {
    x -= w[i];
    if (x <= 0) return list[i];
  }
  return list[0];
};
const noise = (put: Put, r: Rand, list: string[], w?: number[]) => {
  for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, pick(r, list, w));
};
const rim = (put: Put, c: string) => {
  for (let k = 0; k < T; k++) {
    put(k, 0, c);
    put(k, T - 1, c);
    put(0, k, c);
    put(T - 1, k, c);
  }
};
const rect = (put: Put, x0: number, y0: number, x1: number, y1: number, c: string) => {
  for (let y = y0; y <= y1; y++) for (let x = x0; x <= x1; x++) put(x, y, c);
};
const ri = (r: Rand, n = T) => Math.floor(r() * n);

const P = PAL;
// the tiles, in atlas order; a tile's place is its index
const PAINTERS: [string, Painter][] = [
  ['grass', (put, r) => {
    for (let y = 0; y < T; y += 2)
      for (let x = 0; x < T; x += 2) {
        const c = pick(r, P.grass.slice(0, 3), [5, 3, 2]);
        put(x, y, c); put(x + 1, y, c); put(x, y + 1, c); put(x + 1, y + 1, pick(r, [c, P.grass[3]], [4, 1]));
      }
    for (let i = 0; i < 7; i++) { const x = ri(r), y = ri(r, T - 1); put(x, y, P.grass[4]); put(x, y + 1, P.grass[3]); }
    if (r() < 0.9) put(ri(r), ri(r), '#F4F1DC');
  }],
  ['grassSide', (put, r) => {
    // the island's cut edge: warm earth in strata under a thin moss line
    const bands = ['#B9875C', '#A9764E', '#C99868', '#9A6A45', '#B07E55'];
    for (let y = 0; y < T; y++) { const b = bands[Math.floor((y + 1) / 3) % bands.length]; for (let x = 0; x < T; x++) put(x, y, r() < 0.12 ? P.dirt[3] : b); }
    for (let i = 0; i < 5; i++) { const x = ri(r, 15), y = 4 + ri(r, 11); put(x, y, '#D8C2A0'); put(x + 1, y, '#C7AE88'); }
    for (let x = 0; x < T; x++) { put(x, 0, P.grass[1]); put(x, 1, (x * 7) % 5 < 2 ? P.grass[3] : '#B9875C'); }
  }],
  ['dirt', (put, r) => { noise(put, r, P.dirt, [5, 3, 2, 1]); for (let i = 0; i < 7; i++) put(ri(r), ri(r), P.stone[3]); }],
  ['stone', (put, r) => {
    noise(put, r, P.stone.slice(0, 3), [4, 3, 2]);
    for (let x = 0; x < T; x++) { put(x, 5 + (x % 7 === 0 ? 1 : 0), P.stone[3]); put(x, 11 + (x % 5 === 0 ? -1 : 0), P.stone[3]); }
    for (let i = 0; i < 4; i++) { const x = ri(r), y = ri(r); put(x, y, P.stone[3]); put(x + 1, y, P.stone[3]); }
  }],
  ['sand', (put, r) => { noise(put, r, P.sand.slice(0, 3), [5, 3, 2]); for (let i = 0; i < 6; i++) put(ri(r), ri(r), P.sand[3]); }],
  ['turf', (put, r) => {
    for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, (Math.floor(x / 4) + Math.floor(y / 4)) % 2 ? P.turf[0] : P.turf[1]);
    for (let i = 0; i < 10; i++) put(ri(r), ri(r), P.turf[r() < 0.5 ? 2 : 3]);
  }],
  ['cobble', (put, r) => {
    rect(put, 0, 0, 15, 15, P.cobble[3]);
    for (let row = 0; row < 4; row++) {
      const off = row % 2 ? 2 : 0;
      for (let k = -1; k < 4; k++) {
        const x0 = k * 4 + off + 1, y0 = row * 4 + 1, c = pick(r, P.cobble.slice(0, 3));
        for (let y = y0; y < y0 + 3; y++) for (let x = x0; x < x0 + 3; x++) put(((x % T) + T) % T, y, c);
        put(((x0 % T) + T) % T, y0, P.cobble[2]);
      }
    }
  }],
  ['plaza', (put, r) => {
    for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, x % 8 === 0 || y % 8 === 0 ? P.plaza[3] : P.plaza[(Math.floor(x / 8) + 2 * Math.floor(y / 8)) % 3]);
    for (let i = 0; i < 6; i++) put(1 + ri(r, 15), 1 + ri(r, 15), P.plaza[2]);
  }],
  ['path', (put, r) => { noise(put, r, ['#E9DCC4', '#DFD0B4', '#F1E6D2'], [5, 3, 2]); for (let i = 0; i < 5; i++) put(ri(r), ri(r), '#CDBB9B'); }],
  ['plank', (put, r) => {
    for (let b = 0; b < 4; b++) {
      const c = P.plank[b % 3];
      for (let y = b * 4; y < b * 4 + 4; y++) for (let x = 0; x < T; x++) put(x, y, y === b * 4 + 3 ? P.plank[3] : r() < 0.12 ? P.plank[(b + 1) % 3] : c);
      const j = (b * 7 + 3) % T;
      for (let y = b * 4; y < b * 4 + 3; y++) put(j, y, P.plank[3]);
    }
  }],
  ['darkwood', (put, r) => { for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, x % 4 === 3 ? P.darkwood[3] : r() < 0.2 ? P.darkwood[2] : P.darkwood[x % 8 < 4 ? 0 : 1]); }],
  ['bark', (put, r) => { for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, x % 5 === 1 && r() < 0.8 ? P.bark[3] : pick(r, P.bark.slice(0, 3), [4, 3, 1])); }],
  ['logTop', (put) => { for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) { const d = Math.max(Math.abs(x - 7.5), Math.abs(y - 7.5)); put(x, y, d > 6.5 ? P.bark[1] : Math.floor(d) % 3 === 0 ? '#B98756' : '#D6A56E'); } }],
  ['plaster', (put, r) => { noise(put, r, P.plaster.slice(0, 3), [6, 3, 2]); for (let i = 0; i < 5; i++) put(ri(r), ri(r), P.plaster[3]); }],
  ['brick', (put) => {
    for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) { const row = Math.floor(y / 4), xo = (x + (row % 2) * 4) % T; put(x, y, y % 4 === 3 || xo % 8 === 7 ? P.brick[3] : P.brick[(row + Math.floor(xo / 8)) % 3]); }
  }],
  ['roof', (put, r) => {
    for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) { const row = Math.floor(y / 4), ly = y % 4, xo = (x + (row % 2) * 2) % 4; put(x, y, ly === 3 ? P.roof[2] : ly === 0 && xo === 0 ? P.roof[1] : r() < 0.1 ? P.roof[1] : P.roof[ly === 0 ? 3 : 0]); }
  }],
  ['metal', (put, r) => { noise(put, r, P.metal.slice(0, 3), [5, 3, 1]); rim(put, P.metal[3]); for (const [x, y] of [[2, 2], [13, 2], [2, 13], [13, 13]]) put(x, y, P.metal[2]); }],
  ['iron', (put, r) => noise(put, r, P.iron.slice(0, 3), [5, 3, 1])],
  ['white', (put) => rect(put, 0, 0, 15, 15, '#FFFFFF')],
  ['cloth', (put, r) => { noise(put, r, P.cloth, [6, 3, 1]); for (let x = 0; x < T; x += 2) put(x, 15, '#D4D4D4'); }],
  ['hedge', (put, r) => { noise(put, r, P.leaf.slice(0, 4), [4, 4, 2, 2]); for (let i = 0; i < 8; i++) { const x = ri(r), y = ri(r); put(x, y, P.leaf[4]); put(x, y + 1, P.leaf[3]); } }],
  ['leaf', (put, r) => {
    noise(put, r, [P.leaf[1], P.leaf[3]], [3, 2]);
    for (let i = 0; i < 14; i++) { const x = ri(r), y = ri(r), c = r() < 0.5 ? P.leaf[0] : P.leaf[2]; put(x, y, c); put(x + 1, y, c); put(x, y + 1, c); if (r() < 0.5) put(x + 1, y - 1, P.leaf[4]); }
  }],
  ['pine', (put, r) => { for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, (x + y * 2) % 6 < 2 ? P.pine[3] : pick(r, P.pine.slice(0, 3), [4, 3, 2])); }],
  ['blossom', (put, r) => {
    noise(put, r, [P.blossom[1], P.blossom[3]], [4, 1]);
    for (let i = 0; i < 16; i++) { const x = ri(r), y = ri(r); put(x, y, P.blossom[r() < 0.6 ? 0 : 2]); put(x + 1, y, P.blossom[0]); }
    for (let i = 0; i < 4; i++) put(ri(r), ri(r), '#FFFFFF');
  }],
  ['crate', (put, r) => { for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, r() < 0.1 ? P.cloth[2] : P.cloth[0]); rim(put, '#9A9A9A'); for (let k = 2; k < 14; k++) put(k, k, '#B5B5B5'); rect(put, 1, 1, 14, 1, '#BDBDBD'); }],
  ['cork', (put, r) => noise(put, r, ['#C99A62', '#B98853', '#D9AE79'], [4, 3, 2])],
  ['water', (put, r) => {
    noise(put, r, P.water.slice(0, 3), [4, 4, 1]);
    for (const [x, y] of [[2, 4], [9, 11]]) { for (let k = 0; k < 4; k++) put(x + k, y, P.water[3]); put(x + 4, y + 1, P.water[2]); }
  }],
  ['foam', (put, r) => noise(put, r, ['#FFFFFF', '#E6F6FA', '#CDEEF6'], [3, 3, 2])],
  ['glass', (put) => { rect(put, 0, 0, 15, 15, P.glass[1]); for (let k = 0; k < 5; k++) { put(3 + k, 10 - k, P.glass[2]); put(4 + k, 10 - k, P.glass[2]); } rim(put, P.glass[0]); }],
  ['window', (put) => {
    rect(put, 0, 0, 15, 15, '#FFFFFF'); rect(put, 2, 2, 13, 13, '#C7E3EE');
    for (let k = 0; k < 4; k++) { put(4 + k, 7 - k, '#F4FBFD'); put(5 + k, 7 - k, '#F4FBFD'); }
    rect(put, 7, 2, 8, 13, '#FFFFFF'); rect(put, 2, 7, 13, 8, '#FFFFFF'); rim(put, '#8E6A48'); rect(put, 1, 1, 14, 1, '#A57E58');
  }],
  ['windowLit', (put) => {
    rect(put, 0, 0, 15, 15, '#FFF0C8'); rect(put, 2, 2, 13, 13, '#FFC864'); rect(put, 3, 3, 12, 6, '#FFDF97');
    rect(put, 7, 2, 8, 13, '#FFF0C8'); rect(put, 2, 7, 13, 8, '#FFF0C8'); rim(put, '#8E6A48');
  }],
  ['door', (put) => {
    rect(put, 0, 0, 15, 15, '#8E5C3A');
    for (let x = 1; x < 15; x++) if (x % 4 === 0) rect(put, x, 1, x, 14, '#74482C');
    rect(put, 3, 2, 12, 5, '#A8D0E0'); rect(put, 7, 2, 8, 5, '#8E5C3A'); put(11, 9, P.yellow); put(11, 10, '#C89A2E'); rim(put, '#5E3A22');
  }],
  ['facade', (put) => {
    rect(put, 0, 0, 15, 15, '#E8EBEF'); rect(put, 0, 0, 15, 1, '#C9D0D8');
    for (const x0 of [1, 5, 9, 13]) { rect(put, x0, 4, x0 + 2, 13, '#7FA6C8'); put(x0, 5, '#BFD6E8'); put(x0, 6, '#BFD6E8'); }
  }],
  ['facadeNight', (put, r) => { rect(put, 0, 0, 15, 15, '#3A4252'); rect(put, 0, 0, 15, 1, '#2B313D'); for (const x0 of [1, 5, 9, 13]) rect(put, x0, 4, x0 + 2, 13, r() < 0.65 ? '#FFD08A' : '#273042'); }],
  ['lantern', (put) => { rect(put, 0, 0, 15, 15, '#FFE6A8'); rect(put, 3, 3, 12, 12, '#FFF6D8'); rim(put, '#3B3E46'); rect(put, 7, 0, 8, 15, '#3B3E46'); }],
  ['glow', (put) => rect(put, 0, 0, 15, 15, '#FFFFFF')],
  ['screen', (put) => { rect(put, 0, 0, 15, 15, '#BEEFF6'); for (let y = 3; y < 14; y += 3) rect(put, 2, y, 4 + ((y * 5) % 9), y, '#69C9DA'); rim(put, '#2A2D33'); }],
  ['stripe', (put) => { for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, Math.floor((x + y) / 4) % 2 ? '#FFFFFF' : P.red); }],
  ['cone', (put) => { rect(put, 0, 0, 15, 15, P.orange); rect(put, 0, 6, 15, 9, '#FFFFFF'); for (let x = 0; x < T; x += 3) put(x, 0, '#D8701E'); }],
  ['face', (put) => { rect(put, 0, 0, 15, 15, '#FFFFFF'); rect(put, 2, 10, 3, 10, '#F7B3A8'); rect(put, 12, 10, 13, 10, '#F7B3A8'); rect(put, 7, 11, 8, 11, '#B05C4C'); }],
  ['skin', (put) => { rect(put, 0, 0, 15, 15, '#FFFFFF'); for (let x = 0; x < T; x += 5) put(x, 15, '#F2F2F2'); }],
  ['hair', (put, r) => { for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) put(x, y, (x + (y >> 2)) % 3 === 0 ? '#D8D8D8' : r() < 0.15 ? '#EBEBEB' : '#FFFFFF'); }],
  ['shirt', (put, r) => { noise(put, r, ['#FFFFFF', '#F3F3F3'], [5, 2]); rect(put, 6, 15, 9, 15, '#DADADA'); }],
  ['paper', (put) => { rect(put, 0, 0, 15, 15, '#FFFDF6'); for (let y = 3; y < 14; y += 3) rect(put, 2, y, 12 - (y % 5), y, '#C9C3B4'); }],
  ['gold', (put, r) => noise(put, r, ['#E2B54B', '#D3A23A', '#F0CB6A'], [4, 3, 2])],
  ['clock', (put) => {
    rect(put, 0, 0, 15, 15, '#FFFDF6'); rim(put, '#4C5566'); rect(put, 1, 1, 14, 1, '#4C5566');
    for (const [x, y] of [[7, 2], [13, 7], [7, 13], [2, 7]]) put(x, y, '#4C5566');
    rect(put, 7, 4, 7, 8, '#1E2028'); rect(put, 8, 8, 11, 8, '#1E2028');
  }],
  ['slate', (put, r) => { for (let y = 0; y < T; y++) for (let x = 0; x < T; x++) { const xo = (x + (Math.floor(y / 4) % 2) * 3) % 6; put(x, y, y % 4 === 3 ? '#5C6678' : xo === 0 ? '#6E7A8E' : r() < 0.15 ? '#8E9AAE' : '#7E8A9E'); } }],
];

/** Each tile's cell, counted from the bottom row (textures flip on upload). */
export const TILE: Record<string, [number, number]> = Object.fromEntries(PAINTERS.map(([name], i) => [name, [i % N, N - 1 - Math.floor(i / N)]]));

/** Paints the atlas into a texture: nearest up close, mipmapped far away. */
export function paintAtlas(): THREE.CanvasTexture {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = N * CELL;
  const ctx = canvas.getContext('2d')!;
  // each cell is written whole as pixels: a canvas-to-canvas copy is deferred in WebKit and would take the next
  // tile's pixels from a scratch canvas painted again in the meantime
  const tile = new Uint8ClampedArray(T * T * 4);
  PAINTERS.forEach(([, paint], i) => {
    tile.fill(0);
    const r = rng((i + 1) * 7919 + 13);
    const put: Put = (x, y, c) => {
      if (x < 0 || y < 0 || x >= T || y >= T || !c) return;
      const n = parseInt(c.slice(1), 16),
        k = (y * T + x) * 4;
      tile.set([n >> 16, (n >> 8) & 255, n & 255, 255], k);
    };
    paint(put, r);
    // the tile, wrapped into the gutter on every side
    const cell = ctx.createImageData(CELL, CELL);
    for (let y = 0; y < CELL; y++)
      for (let x = 0; x < CELL; x++) {
        const tx = (((x - G) % T) + T) % T,
          ty = (((y - G) % T) + T) % T;
        cell.data.set(tile.subarray((ty * T + tx) * 4, (ty * T + tx) * 4 + 4), (y * CELL + x) * 4);
      }
    ctx.putImageData(cell, (i % N) * CELL, Math.floor(i / N) * CELL);
  });
  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  tex.magFilter = THREE.NearestFilter;
  tex.minFilter = THREE.NearestMipmapLinearFilter;
  tex.generateMipmaps = true;
  return tex;
}
