// Night bloom on the High tier: the lit parts (windows and lamps, the glow attribute) are drawn again into a
// half-size target as a glow-only pass and blurred at quarter size, before the frame; the frame then adds it on top
// in its own pass, so a tile GPU never stores and reloads the canvas between them. There is no full-size scene
// target, so the bloom costs about 5 MB and only exists while it is drawn.
import * as THREE from 'three';
import type { VoxelUniforms } from './shader';

/** The world's chunks join this layer, so one render with an override draws only them. */
const GLOW_LAYER = 7;
const FS_VERT = /* glsl */ `varying vec2 vUv; void main() { vUv = position.xy * 0.5 + 0.5; gl_Position = vec4(position.xy, 0.0, 1.0); }`;

interface Targets {
  w: number;
  h: number;
  half: THREE.WebGLRenderTarget;
  qa: THREE.WebGLRenderTarget;
  qb: THREE.WebGLRenderTarget;
}

export class Bloom {
  private t: Targets | null = null;
  private readonly ortho = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
  private readonly quad: THREE.BufferGeometry;
  private readonly glowMat: THREE.ShaderMaterial;
  private readonly blur: { m: THREE.ShaderMaterial; sc: THREE.Scene };
  private readonly comp: { m: THREE.ShaderMaterial; sc: THREE.Scene };
  private readonly size = new THREE.Vector2();

  constructor(U: VoxelUniforms) {
    this.quad = new THREE.BufferGeometry();
    this.quad.setAttribute('position', new THREE.Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
    this.glowMat = new THREE.ShaderMaterial({
      uniforms: { uBoost: U.glowBoost },
      vertexShader: /* glsl */ `attribute float glow; varying vec3 vC; varying float vG;
      void main() { vC = color; vG = glow; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`,
      fragmentShader: /* glsl */ `uniform float uBoost; varying vec3 vC; varying float vG;
      void main() { gl_FragColor = vec4(vC * vG * min(uBoost, 1.6) * 0.8, 1.0); }`,
      vertexColors: true,
    });
    this.blur = this.pass(
      /* glsl */ `uniform sampler2D tSrc; uniform vec2 uDir; varying vec2 vUv;
    void main() { vec3 c = texture2D(tSrc, vUv).rgb * 0.2270;
      c += (texture2D(tSrc, vUv + uDir * 1.3846).rgb + texture2D(tSrc, vUv - uDir * 1.3846).rgb) * 0.3162;
      c += (texture2D(tSrc, vUv + uDir * 3.2308).rgb + texture2D(tSrc, vUv - uDir * 3.2308).rgb) * 0.0703;
      gl_FragColor = vec4(c, 1.0); }`,
      { tSrc: { value: null }, uDir: { value: new THREE.Vector2() } },
    );
    this.comp = this.pass(
      /* glsl */ `uniform sampler2D tBloom; uniform float uStrength; varying vec2 vUv;
    void main() { gl_FragColor = vec4(texture2D(tBloom, vUv).rgb * uStrength, 1.0); }`,
      { tBloom: { value: null }, uStrength: { value: 1.1 } },
    );
    this.comp.m.blending = THREE.AdditiveBlending;
    this.comp.m.transparent = true;
  }

  private pass(frag: string, uniforms: Record<string, THREE.IUniform>) {
    const m = new THREE.ShaderMaterial({ uniforms, vertexShader: FS_VERT, fragmentShader: frag, depthTest: false, depthWrite: false });
    const mesh = new THREE.Mesh(this.quad, m);
    mesh.frustumCulled = false;
    const sc = new THREE.Scene();
    sc.add(mesh);
    return { m, sc };
  }

  get active() {
    return !!this.t;
  }

  /** Draws the glow and blurs it, before the frame: the canvas is not bound again until the frame itself. */
  prepare(renderer: THREE.WebGLRenderer, scene: THREE.Scene, camera: THREE.Camera) {
    renderer.getDrawingBufferSize(this.size);
    const t = this.targets(this.size.x, this.size.y);
    scene.traverse((o) => {
      const m = o as THREE.Mesh;
      if (m.isMesh && !(m instanceof THREE.InstancedMesh) && m.geometry.attributes.glow && !(m.material as THREE.Material).transparent) m.layers.enable(GLOW_LAYER);
    });
    const clear = renderer.getClearColor(new THREE.Color()),
      alpha = renderer.getClearAlpha();
    renderer.setRenderTarget(t.half);
    renderer.setClearColor(0x000000, 1);
    renderer.clear();
    const mask = camera.layers.mask,
      bg = scene.background;
    camera.layers.set(GLOW_LAYER);
    scene.overrideMaterial = this.glowMat;
    scene.background = null;
    renderer.render(scene, camera);
    camera.layers.mask = mask;
    scene.overrideMaterial = null;
    scene.background = bg;
    const bu = this.blur.m.uniforms;
    bu.tSrc.value = t.half.texture;
    bu.uDir.value.set(2 / t.half.width, 0);
    renderer.setRenderTarget(t.qa);
    renderer.render(this.blur.sc, this.ortho);
    bu.tSrc.value = t.qa.texture;
    bu.uDir.value.set(0, 1 / t.qa.height);
    renderer.setRenderTarget(t.qb);
    renderer.render(this.blur.sc, this.ortho);
    this.comp.m.uniforms.tBloom.value = t.qb.texture;
    renderer.setRenderTarget(null);
    renderer.setClearColor(clear, alpha);
  }

  /** Adds the blurred glow over the frame just drawn, in the frame's own pass. */
  composite(renderer: THREE.WebGLRenderer) {
    const auto = renderer.autoClear;
    renderer.autoClear = false;
    renderer.render(this.comp.sc, this.ortho);
    renderer.autoClear = auto;
  }

  private targets(w: number, h: number): Targets {
    if (this.t && this.t.w === w && this.t.h === h) return this.t;
    this.drop();
    const mk = (a: number, b: number, depth: boolean) => new THREE.WebGLRenderTarget(Math.max(1, a), Math.max(1, b), { type: THREE.UnsignedByteType, depthBuffer: depth, stencilBuffer: false });
    return (this.t = { w, h, half: mk(w >> 1, h >> 1, true), qa: mk(w >> 2, h >> 2, false), qb: mk(w >> 2, h >> 2, false) });
  }

  /** Frees the targets: the bloom is off (another tier, or day). */
  drop() {
    if (!this.t) return;
    for (const k of ['half', 'qa', 'qb'] as const) this.t[k].dispose();
    this.t = null;
  }

  dispose() {
    this.drop();
    this.quad.dispose();
    for (const m of [this.glowMat, this.blur.m, this.comp.m]) m.dispose();
  }
}
