import * as THREE from 'three';
import { describe, expect, it } from 'vitest';
import type { ResidentNode } from '../spec';
import { Blocks, releaseAfterUpload, setRange, SIGN_TILE, type VoxelMaterials } from './blocks';
import { PARTS, VoxelPeople, partsOf } from './people';
import { CardPool, Shelves } from './signs';

const resident = (id: string, lod: 0 | 1 | 2 = 1, x = 0): ResidentNode => ({ key: `r:${id}`, id, name: id, lod, x, z: 0, yaw: 0, pose: 'type', hue: '#4A80DD', seed: 3, kind: 'session', priority: 0 });
const materials = () => ({ solid: new THREE.MeshLambertMaterial(), solidInstanced: new THREE.MeshLambertMaterial() }) as unknown as VoxelMaterials;

describe('block mesher', () => {
  it('leaves out the underside the camera never sees, unless a box asks for it', () => {
    const b = new Blocks().box(0, 0, 0, 1, 1, 1, 'white');
    expect(b.vertices).toBe(5 * 4);
    expect(b.geometry().index!.count).toBe(5 * 6);
    expect(new Blocks().box(0, 0, 0, 1, 1, 1, { all: 'white', bottom: 'white' }).vertices).toBe(6 * 4);
    expect(new Blocks().box(0, 0, 0, 1, 1, 1, 'white', '#fff', { skip: ['px', 'nx'] }).vertices).toBe(3 * 4);
  });

  it('splits boxes into chunk meshes by where they stand', () => {
    const b = new Blocks(48).box(0, 0, 0, 1, 1, 1, 'white').box(10, 0, 0, 11, 1, 1, 'white').box(60, 0, 0, 61, 1, 1, 'white');
    expect(b.geometries().size).toBe(2);
  });

  it('rewrites only a marked range: a window lights, the wall beside it stays', () => {
    const b = new Blocks();
    b.box(0, 0, 0, 4, 3, 1, 'white', '#808080');
    const win = b.mark(() => b.box(1, 1, 1, 2, 2, 1.1, 'white', '#000000', { faces: ['pz'] }));
    b.geometries();
    setRange(win, { color: '#ffffff', glow: 1 });
    const geo = win.geo!;
    const glow = geo.attributes.glow as THREE.BufferAttribute;
    for (let i = win.start; i < win.end; i++) expect(glow.getX(i)).toBe(1);
    expect(win.end - win.start).toBe(4);
    // the wall is in its own chunk, untouched
    expect(b.geometries().size).toBe(2);
  });
});

describe('packed vertices', () => {
  it('stores normals, colours, tiles and glow as bytes, and a sign face as the sign tile', () => {
    const g = new Blocks().box(0, 0, 0, 1, 1, 1, 'white', '#ff0000', { glow: 1 }).box(2, 0, 0, 3, 1, 0.1, 'sign', '#ffffff', { faces: ['pz'], rect: [0, 0, 1, 1] }).geometry();
    expect(g.attributes.normal.array).toBeInstanceOf(Int8Array);
    expect(g.attributes.color.array).toBeInstanceOf(Uint8Array);
    expect(g.attributes.tile.array).toBeInstanceOf(Uint8Array);
    expect(g.attributes.glow.array).toBeInstanceOf(Uint8Array);
    expect((g.attributes.normal as THREE.BufferAttribute).normalized && (g.attributes.color as THREE.BufferAttribute).normalized).toBe(true);
    // the top face points up, the red tint and full glow read back as 1
    const n = g.attributes.normal as THREE.BufferAttribute,
      c = g.attributes.color as THREE.BufferAttribute;
    expect([n.getX(8), n.getY(8), n.getZ(8)]).toEqual([0, 1, 0]);
    expect(c.getX(8)).toBeCloseTo(1, 2);
    expect((g.attributes.glow as THREE.BufferAttribute).getX(0)).toBeCloseTo(1, 2);
    const t = g.attributes.tile as THREE.BufferAttribute,
      last = t.count - 1;
    expect([t.getX(last), t.getY(last)]).toEqual(SIGN_TILE);
  });

  it('drops a static chunk’s CPU copy once it is uploaded, keeping its size for the count', () => {
    const g = new Blocks().box(0, 0, 0, 1, 1, 1, 'white').geometry();
    const pos = g.attributes.position as THREE.BufferAttribute;
    const before = pos.array.byteLength;
    releaseAfterUpload(g);
    expect(g.userData.bytes).toBeGreaterThan(before);
    // the renderer calls this after it uploads the buffer
    pos.onUploadCallback.call(pos);
    expect(pos.array.length).toBe(0);
  });
});

describe('sign sheet', () => {
  it('fills a shelf left to right, starts a new one, and says when the area is full', () => {
    const s = new Shelves();
    const a = s.take(1000, 100)!,
      b = s.take(1000, 100)!,
      c = s.take(1000, 100)!;
    expect([a.x, a.y]).toEqual([0, 0]);
    expect([b.x, b.y]).toEqual([1002, 0]);
    expect([c.x, c.y]).toEqual([0, 102]);
    let n = 3;
    // bounded, so a shelf that never fills fails instead of hanging
    while (n < 100 && s.take(1000, 100)) n++;
    expect(n).toBeLessThan(12);
    s.reset();
    expect(s.take(10, 10)!.y).toBe(0);
  });

  it('shares one card between desks with the same item, and frees it after the last one leaves', () => {
    const p = new CardPool();
    const a = p.take('fix login')!,
      b = p.take('fix login')!;
    expect(a.fresh).toBe(true);
    expect(b.fresh).toBe(false);
    expect(b.slot).toEqual(a.slot);
    p.give('fix login');
    expect(p.inUse).toBe(1);
    p.give('fix login');
    expect(p.inUse).toBe(0);
    let n = 0;
    while (n < 10_000 && p.take(`item ${n}`)) n++;
    // every card is in use: the next desk goes without one instead of evicting another
    expect(p.take('one more')).toBeNull();
    p.give('item 0');
    expect(p.take('one more')!.fresh).toBe(true);
  });
});

describe('block people', () => {
  it('draws every resident in two instanced meshes and a blob each, with no more boxes than its slots', () => {
    const M = materials();
    const people = new VoxelPeople(M, 8);
    people.sync([resident('a'), resident('b'), resident('c', 0)], false);
    // instanced boxes have a material of their own, so the town's plain chunks never switch its program
    expect([people.heads.material, people.cubes.material]).toEqual([M.solidInstanced, M.solidInstanced]);
    expect(people.cubes.material).not.toBe(M.solid);
    expect(people.count).toBe(2);
    expect(people.heads.count).toBe(2);
    expect(people.cubes.count).toBe(2 * PARTS);
    expect(people.blobs.count).toBe(2);
    expect(people.group.children).toHaveLength(3);
    // residents never enter the shadow map: it is drawn only when the sun or a building changes
    expect(people.cubes.castShadow || people.heads.castShadow).toBe(false);
  });

  it('gives a leaving resident’s slot to the next arrival, so the draw never grows with churn', () => {
    const people = new VoxelPeople(materials(), 4);
    people.sync([resident('a'), resident('b'), resident('c')], false);
    for (let i = 0; i < 50; i++) people.sync([resident('a'), resident('b'), resident(`new${i}`)], false);
    expect(people.count).toBe(3);
    expect(people.heads.count).toBe(3);
  });

  it('skips residents past its capacity instead of overflowing the buffers', () => {
    const people = new VoxelPeople(materials(), 2);
    people.sync([resident('a'), resident('b'), resident('c')], false);
    expect(people.count).toBe(2);
    expect(people.heads.count).toBe(2);
  });

  it('only moves residents in the street tier', () => {
    const people = new VoxelPeople(materials(), 4);
    people.sync([resident('far', 1), resident('near', 2)], false);
    expect(people.fullCount).toBe(1);
  });

  it('fits every role and accessory in its box slots', () => {
    let most = 0;
    for (const hat of [null, 'hardhat', 'beret', 'visor'])
      for (const acc of ['none', 'glasses', 'headphones', 'scarf'] as const)
        for (const style of ['crop', 'bun', 'bob', 'beanie', 'spiky', 'tail'] as const)
          for (const role of [undefined, 'builder', 'reviewer', 'designer', 'qa', 'research']) {
            const raw = partsOf({ style, acc, hat, accent: '#F2C14E' }, { shirt: '#fff', skin: '#fff', hair: '#000', pants: '#555', under: '#eee', hem: '#333', accent: '#F2C14E', role });
            most = Math.max(most, raw.length);
          }
    expect(most).toBeLessThanOrEqual(PARTS);
  });
});
