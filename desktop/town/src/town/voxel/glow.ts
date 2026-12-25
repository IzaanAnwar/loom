// Night glow without a post pass: every lamp, lit window and busy home gets one soft additive sprite, all of them
// in one draw (points). The halo steps in three rings, like the lamp pools on the ground. High adds a real bloom at
// half resolution at night (see ../pipeline.ts); Balanced and Low stop here.
import * as THREE from 'three';

export const GLOW_MAX = 1024;

export class Glow {
  readonly points: THREE.Points;
  private readonly pos = new Float32Array(GLOW_MAX * 3);
  private readonly col = new Float32Array(GLOW_MAX * 3);
  private readonly size = new Float32Array(GLOW_MAX);
  private readonly uniforms = { uScale: { value: 800 }, uAmount: { value: 0 } };
  private readonly c = new THREE.Color();
  count = 0;

  constructor() {
    const geo = new THREE.BufferGeometry();
    geo.setAttribute('position', new THREE.BufferAttribute(this.pos, 3));
    geo.setAttribute('color', new THREE.BufferAttribute(this.col, 3));
    geo.setAttribute('size', new THREE.BufferAttribute(this.size, 1));
    geo.setDrawRange(0, 0);
    const mat = new THREE.ShaderMaterial({
      uniforms: this.uniforms,
      vertexShader: /* glsl */ `attribute float size; uniform float uScale; varying vec3 vC;
    void main() { vC = color; vec4 mv = modelViewMatrix * vec4(position, 1.0); gl_Position = projectionMatrix * mv; gl_PointSize = clamp(size * uScale / -mv.z, 1.0, 480.0); }`,
      fragmentShader: /* glsl */ `uniform float uAmount; varying vec3 vC;
    void main() { float d = length(gl_PointCoord - 0.5) * 2.0; if (d > 1.0) discard;
      float f = pow(1.0 - d, 2.2); f = mix(f, floor(f * 3.0 + 0.5) / 3.0, 0.35);
      gl_FragColor = vec4(vC * f * uAmount, 1.0); }`,
      vertexColors: true,
      transparent: true,
      depthWrite: false,
      blending: THREE.AdditiveBlending,
    });
    this.points = new THREE.Points(geo, mat);
    this.points.renderOrder = 5;
    this.points.raycast = () => {};
    this.points.frustumCulled = false;
    this.points.visible = false;
  }

  clear() {
    this.count = 0;
  }

  add(x: number, y: number, z: number, color: string, s: number) {
    if (this.count >= GLOW_MAX) return;
    this.c.set(color);
    const n = this.count++;
    this.pos.set([x, y, z], n * 3);
    this.col.set([this.c.r, this.c.g, this.c.b], n * 3);
    this.size[n] = s;
  }

  /** Uploads what was added, at `amount` (0 hides them). */
  commit(amount: number) {
    const g = this.points.geometry;
    g.setDrawRange(0, this.count);
    for (const k of ['position', 'color', 'size']) (g.attributes[k] as THREE.BufferAttribute).needsUpdate = true;
    this.uniforms.uAmount.value = amount;
    this.points.visible = this.count > 0 && amount > 0;
  }

  /** The point scale follows the drawing buffer's height and the camera's field of view. */
  resize(heightPx: number, fovDeg: number) {
    this.uniforms.uScale.value = heightPx / (2 * Math.tan(THREE.MathUtils.degToRad(fovDeg) / 2));
  }

  dispose() {
    this.points.geometry.dispose();
    (this.points.material as THREE.Material).dispose();
  }
}
