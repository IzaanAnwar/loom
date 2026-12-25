// Static furniture is built from many small meshes; baking merges those that share a material and shadow flags
// into one mesh, so the room costs a few draws instead of hundreds. Plant leaves sway in their shader instead of
// moving as objects, so they bake too.
import * as THREE from 'three';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';

const M4 = new THREE.Matrix4();

/** Replaces the plain meshes under `root` with one merged mesh per material and shadow setting, in `root`'s own
 *  space. Instanced and skinned meshes stay. Returns the merged meshes; their geometry is the caller's to free. */
export function bake(root: THREE.Object3D): THREE.Mesh[] {
  root.updateMatrixWorld(true);
  const toRoot = root.matrixWorld.clone().invert();
  const sets = new Map<string, { mat: THREE.Material; cast: boolean; receive: boolean; order: number; geos: THREE.BufferGeometry[] }>();
  const gone: THREE.Mesh[] = [];
  root.traverse((o) => {
    if (!(o instanceof THREE.Mesh) || o instanceof THREE.InstancedMesh || o instanceof THREE.SkinnedMesh || Array.isArray(o.material)) return;
    const mat = o.material as THREE.Material;
    const key = `${mat.uuid}|${o.castShadow}|${o.receiveShadow}|${o.renderOrder}`;
    let set = sets.get(key);
    if (!set) sets.set(key, (set = { mat, cast: o.castShadow, receive: o.receiveShadow, order: o.renderOrder, geos: [] }));
    const g = o.geometry.clone().applyMatrix4(M4.multiplyMatrices(toRoot, o.matrixWorld));
    for (const name of Object.keys(g.attributes)) if (name !== 'position' && name !== 'normal' && name !== 'uv') g.deleteAttribute(name);
    set.geos.push(g);
    gone.push(o);
  });
  for (const o of gone) o.removeFromParent();
  const out: THREE.Mesh[] = [];
  for (const set of sets.values()) {
    // merging needs all indexed or none
    const mixed = set.geos.some((g) => g.index) && set.geos.some((g) => !g.index);
    const geos = mixed ? set.geos.map((g) => (g.index ? g.toNonIndexed() : g)) : set.geos;
    const merged = mergeGeometries(geos);
    for (const g of new Set([...set.geos, ...geos])) g.dispose();
    if (!merged) continue;
    const m = new THREE.Mesh(merged, set.mat);
    m.castShadow = set.cast;
    m.receiveShadow = set.receive;
    m.renderOrder = set.order;
    root.add(m);
    out.push(m);
  }
  return out;
}

/** Stage time for every swaying material; the world advances it, and reduced motion holds it still. */
export const swayTime = { value: 0 };

/** Makes a leaf material sway in the vertex shader, more the higher the leaf. */
export function sway(mat: THREE.Material) {
  mat.onBeforeCompile = (shader) => {
    shader.uniforms.uSway = swayTime;
    shader.vertexShader =
      'uniform float uSway;\n' +
      shader.vertexShader.replace(
        '#include <begin_vertex>',
        `#include <begin_vertex>
  vec4 swayAt = modelMatrix * vec4(transformed, 1.0);
  float swayK = max(swayAt.y - 0.4, 0.0);
  transformed.x += sin(uSway * 0.9 + swayAt.x * 1.7 + swayAt.z) * 0.025 * swayK;
  transformed.z += sin(uSway * 0.7 + swayAt.z * 1.3) * 0.018 * swayK;`,
      );
  };
}
