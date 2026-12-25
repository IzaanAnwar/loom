import * as THREE from 'three';
import { describe, expect, it } from 'vitest';
import { Selection, type Outlined } from './select';
import { makeUniforms } from './shader';
import { KEYS, Light, lightingFor, makeSky, sunDirFor } from './sky';
import { makeSea, seaMaterial } from './water';
import type { VoxelMaterials } from './blocks';

describe('the hour’s light', () => {
  it('is day at noon, golden near sunset, and night with stars and a moon', () => {
    const noon = lightingFor({ hour: 12, night: false, storm: false });
    expect(noon.sunI).toBeCloseTo(KEYS.day.sunI, 1);
    const late = lightingFor({ hour: 18.6, night: false, storm: false });
    expect(late.sun.getHexString()).not.toBe(noon.sun.getHexString());
    expect(late.sunI).toBeLessThan(noon.sunI);
    const night = lightingFor({ hour: 21.5, night: true, storm: false });
    expect([night.stars, night.moon, night.disc]).toEqual([1, 1, 0]);
    expect(lightingFor({ hour: 12, night: false, storm: true }).cloud).toBeGreaterThan(0);
  });

  it('shades the sea and the sky only where the town leaves them showing', () => {
    const U = makeUniforms();
    const sky = makeSky(U);
    const sea = makeSea(seaMaterial(U), 0);
    // both come after the town's opaque blocks (order 0) and test depth, so covered pixels are never shaded
    expect(sky.mesh.renderOrder).toBeGreaterThan(0);
    expect((sky.mesh.material as THREE.Material).depthTest).toBe(true);
    expect(sea.renderOrder).toBeGreaterThan(0);
    expect((sea.material as THREE.Material).depthTest).toBe(true);
    expect(sky.mesh.renderOrder).toBeGreaterThan(sea.renderOrder);
    sky.dispose();
  });

  it('puts the sun east in the morning and west in the evening', () => {
    expect(sunDirFor(8, false).x).toBeGreaterThan(0);
    expect(sunDirFor(18, false).x).toBeLessThan(0);
    expect(sunDirFor(13, false).y).toBeGreaterThan(sunDirFor(8, false).y);
  });

  it('eases to a new hour and then rests', () => {
    const U = makeUniforms();
    const light = new Light(U, makeSky(U), new THREE.DirectionalLight(), new THREE.HemisphereLight());
    light.set(lightingFor({ hour: 12, night: false, storm: false }));
    light.set(lightingFor({ hour: 21.5, night: true, storm: false }), 1.2);
    let steps = 0;
    while (light.step(1 / 60) && steps < 1000) steps++;
    expect(steps).toBeGreaterThan(60);
    expect(steps).toBeLessThan(80);
    expect(U.exposure.value).toBeCloseTo(KEYS.night.exposure, 5);
    expect(light.step(1 / 60)).toBe(false);
  });
});

describe('the selection outline', () => {
  const two: Outlined = {
    boxes(id, visit) {
      if (id !== 'a') return false;
      const bone = new THREE.Matrix4();
      visit(bone, new THREE.Vector3(0, 0.5, 0), new THREE.Vector3(0.4, 0.6, 0.3));
      visit(bone, new THREE.Vector3(0.3, 0.5, 0), new THREE.Vector3(0.1, 0.5, 0.1));
      return true;
    },
    feet: (id) => (id === 'a' ? { x: 1, y: 0, z: 2, scale: 1 } : null),
  };
  const mats = () => ({ solid: new THREE.MeshLambertMaterial(), highlight: new THREE.MeshLambertMaterial() }) as unknown as VoxelMaterials;

  it('marks the body in the stencil and draws the inflated boxes only outside it, so no line runs between parts', () => {
    const s = new Selection(mats());
    expect(s.hover('a', { home: () => null })).toBe(true);
    expect(s.hover('a', { home: () => null })).toBe(false);
    expect(s.step(0, two)).toBe(2);
    const [mask, hull] = s.group.children as THREE.InstancedMesh[];
    const mm = mask.material as THREE.MeshBasicMaterial,
      hm = hull.material as THREE.MeshBasicMaterial;
    expect([mm.stencilWrite, mm.stencilFunc, mm.stencilZPass, mm.colorWrite]).toEqual([true, THREE.AlwaysStencilFunc, THREE.ReplaceStencilOp, false]);
    expect([hm.stencilWrite, hm.stencilFunc, hm.stencilRef]).toEqual([true, THREE.NotEqualStencilFunc, 1]);
    // the mask draws first; the hull is the same box, bigger
    expect(mask.renderOrder).toBeLessThan(hull.renderOrder);
    const a = new THREE.Matrix4(),
      b = new THREE.Matrix4();
    mask.getMatrixAt(0, a);
    hull.getMatrixAt(0, b);
    const sa = new THREE.Vector3().setFromMatrixScale(a),
      sb = new THREE.Vector3().setFromMatrixScale(b);
    expect(sb.x - sa.x).toBeCloseTo(0.07, 5);
    expect(s.hover(null, { home: () => null })).toBe(true);
    expect(s.step(0, two)).toBe(0);
  });

  it('lights a hovered home and gives its meshes back after', () => {
    const M = mats();
    const s = new Selection(M);
    const wall = new THREE.Mesh(new THREE.BoxGeometry(), M.solid);
    const homes = { home: (id: string) => (id === 'h' ? { meshes: [wall], box: new THREE.Box3(new THREE.Vector3(), new THREE.Vector3(4, 3, 4)) } : null) };
    s.hover('h', homes);
    expect(wall.material).toBe(M.highlight);
    s.hover(null, homes);
    expect(wall.material).toBe(M.solid);
  });

  it('picks with a breathing ring, which asks for ambient frames', () => {
    const s = new Selection(mats());
    expect(s.pick('a')).toBe(true);
    s.step(0, two);
    expect(s.moving).toBe(true);
    s.pick(null);
    s.step(0, two);
    expect(s.moving).toBe(false);
  });
});
