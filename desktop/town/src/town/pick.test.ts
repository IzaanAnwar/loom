import * as THREE from 'three';
import { describe, expect, it } from 'vitest';
import { smallTown } from './fixture';
import { TownModel } from './model';
import { specOf } from './spec';
import { standingAt } from './pick';

describe('picking what stands', () => {
  const m = new TownModel(smallTown());
  const kai = m.residents.get('s-kai')!;
  const spec = specOf(m, { cam: { x: kai.lot!.x, y: 30, z: kai.lot!.z + 30 }, tiers: new Map(), selected: null });
  const from = new THREE.Vector3(kai.lot!.x, 14, kai.lot!.z + 28);
  const toward = (x: number, y: number, z: number) => new THREE.Ray(from, new THREE.Vector3(x, y, z).sub(from).normalize());

  it('a click on a body picks it', () => {
    const n = spec.residents.get('res:s-kai')!;
    expect(standingAt(toward(n.x, 1.2, n.z), spec)).toBe('s-kai');
  });

  it('a click high on a house wall picks its session, though the ground behind it is past the house', () => {
    const ray = toward(kai.lot!.x + 2.5, 5.5, kai.lot!.z - 3 + 4.6);
    const ground = ray.intersectPlane(new THREE.Plane(new THREE.Vector3(0, 1, 0), 0), new THREE.Vector3())!;
    expect(ground.z).toBeLessThan(kai.lot!.z - 3 - 4.6);
    expect(standingAt(ray, spec)).toBe('s-kai');
  });

  it('a click on open sky picks nothing', () => {
    expect(standingAt(new THREE.Ray(from, new THREE.Vector3(0, 1, 0)), spec)).toBeNull();
  });
});
