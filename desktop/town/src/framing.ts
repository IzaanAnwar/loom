// Where the camera stands to frame the room: the pods in use, everyone standing elsewhere, and the owner's board.
import * as THREE from 'three';
import type { Floor, Point } from './layout';

const POLAR = 0.86;
const AZIMUTH = 0.42;

/** The occupied area's box on the floor. */
function occupied(floor: Floor, pods: Set<number>, taken: Set<number>, people: Iterable<{ pos: Point }>) {
  let x0 = Infinity,
    x1 = -Infinity,
    z0 = Infinity,
    z1 = -Infinity;
  for (const i of pods) {
    if (!taken.has(i)) continue;
    const l = floor.lots[i];
    x0 = Math.min(x0, l.x - 2.7);
    x1 = Math.max(x1, l.x + 2.7);
    z0 = Math.min(z0, l.z - 3.2);
    z1 = Math.max(z1, l.z + 2.3);
  }
  // wherever someone stands: the door, the coffee corner
  for (const { pos } of people) {
    x0 = Math.min(x0, pos.x - 1);
    x1 = Math.max(x1, pos.x + 1);
    z0 = Math.min(z0, pos.z - 1);
    z1 = Math.max(z1, pos.z + 1);
  }
  if (!Number.isFinite(x0)) ({ x0, x1, z0, z1 } = floor.bounds);
  x1 = Math.max(x1, floor.boardRight);
  z0 = Math.min(z0, floor.bounds.z0 + 0.4);
  return { x0, x1, z0, z1 };
}

/** The camera position and target that frame the occupied area, found by bisecting the distance. */
export function fitView(camera: THREE.PerspectiveCamera, floor: Floor, pods: Set<number>, taken: Set<number>, people: Iterable<{ pos: Point }>) {
  const { x0, x1, z0, z1 } = occupied(floor, pods, taken, people);
  const target = new THREE.Vector3((x0 + x1) / 2, 0.8, (z0 + z1) / 2);
  const cam = camera.clone();
  const place = (d: number) => {
    cam.position.set(target.x + d * Math.sin(POLAR) * Math.sin(AZIMUTH), target.y + d * Math.cos(POLAR), target.z + d * Math.sin(POLAR) * Math.cos(AZIMUTH));
    cam.lookAt(target);
    cam.updateMatrixWorld();
  };
  const corners: THREE.Vector3[] = [];
  for (const x of [x0, x1]) for (const z of [z0, z1]) for (const y of [0, 2.2]) corners.push(new THREE.Vector3(x, y, z));
  const fits = (d: number) => {
    place(d);
    return corners.every((c) => {
      const p = c.clone().project(cam);
      return Math.abs(p.x) < 0.98 && p.y < 0.9 && p.y > -0.86;
    });
  };
  let lo = 5,
    hi = 200;
  for (let i = 0; i < 30; i++) {
    const mid = (lo + hi) / 2;
    if (fits(mid)) hi = mid;
    else lo = mid;
  }
  place(hi);
  return { pos: cam.position.clone(), target };
}
