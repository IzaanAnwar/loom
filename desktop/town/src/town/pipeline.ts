// How the town is drawn: the renderer, the quality tiers and the one shadow map. One pass draws the scene straight to
// the canvas, with no MSAA (the pixel ratio supersamples instead) and no post chain. The shadow map is drawn only
// when the sun turns, a building changes or the view moves to a new part of town, never per frame.
import * as THREE from 'three';

export type TierName = 'high' | 'balanced' | 'low';

export interface Tier {
  name: string;
  /** The highest pixel ratio, and the most drawing-buffer pixels, the tier allows. */
  dpr: number;
  maxPx: number;
  /** Shadow map size; 0 has no shadow map (the light field's sun line stands in). */
  shadow: number;
  shadowRadius: number;
  /** A half-size glow pass at night. */
  bloom: boolean;
}

export const TIERS: Record<TierName, Tier> = {
  high: { name: 'High', dpr: 1.5, maxPx: 4.4e6, shadow: 1536, shadowRadius: 3, bloom: true },
  balanced: { name: 'Balanced', dpr: 1.5, maxPx: 3.6e6, shadow: 1024, shadowRadius: 2.5, bloom: false },
  low: { name: 'Low', dpr: 1.0, maxPx: 2.6e6, shadow: 0, shadowRadius: 0, bloom: false },
};

export const isTier = (v: unknown): v is TierName => v === 'high' || v === 'balanced' || v === 'low';

/** The pixel ratio for a `w` x `h` point window: capped by the tier and by its pixel budget, so a full-screen
 *  5K window costs about what a laptop window does. */
export function pixelRatio(device: number, tier: Tier, w: number, h: number): number {
  return Math.max(0.75, Math.min(device || 1, tier.dpr, Math.sqrt(tier.maxPx / Math.max(1, w * h))));
}

/** Picks a tier from the intervals (ms) of the frames drawn while the town opens: Low if frames are slow, High
 *  only with room to spare and never on battery. */
export function autoTier(samples: number[], { onBattery = false, lowPower = false } = {}): TierName {
  if (lowPower) return 'low';
  if (samples.length < 20) return 'balanced';
  const s = [...samples].sort((a, b) => a - b),
    p50 = s[s.length >> 1],
    p90 = s[Math.floor(s.length * 0.9)];
  if (p50 > 24 || p90 > 40) return 'low';
  if (!onBattery && p90 < 17.5 && p50 < 16.9) return 'high';
  return 'balanced';
}

export class Pipeline {
  readonly renderer: THREE.WebGLRenderer;
  tier: Tier = TIERS.balanced;
  tierName: TierName = 'balanced';
  private sun: THREE.DirectionalLight | null = null;
  private fit: { t: THREE.Vector3; r: number } | null = null;
  private aimed = new THREE.Vector3();
  private shadowDirty = true;
  shadowUpdates = 0;

  constructor(host: HTMLElement, capture: boolean) {
    // stencil: the selection outline draws only outside the body it outlines
    this.renderer = new THREE.WebGLRenderer({ antialias: false, alpha: false, stencil: true, preserveDrawingBuffer: capture, powerPreference: 'default' });
    this.reapply();
    this.renderer.shadowMap.type = THREE.PCFShadowMap;
    host.appendChild(this.renderer.domElement);
  }

  /** The renderer state the town draws with, set again after the office borrowed the context. */
  reapply() {
    const r = this.renderer;
    r.setClearColor(0x88b0c8, 1);
    // a frame's numbers cover every pass (shadows too), reset at the start of each frame
    r.info.autoReset = false;
    r.autoClear = true;
    r.outputColorSpace = THREE.SRGBColorSpace;
    r.shadowMap.enabled = !!this.tier.shadow;
    r.shadowMap.autoUpdate = false;
    r.domElement.className = 'town-canvas';
    r.domElement.style.touchAction = 'none';
    this.shadowDirty = true;
  }

  setTier(name: TierName) {
    const t = TIERS[name];
    this.tier = t;
    this.tierName = name;
    this.renderer.shadowMap.enabled = !!t.shadow;
    const s = this.sun;
    if (s) {
      s.castShadow = !!t.shadow;
      if (s.shadow.map && (!t.shadow || s.shadow.mapSize.x !== t.shadow)) {
        s.shadow.map.dispose();
        s.shadow.map = null;
      }
      if (t.shadow) s.shadow.mapSize.set(t.shadow, t.shadow);
      s.shadow.radius = t.shadowRadius;
    }
    this.shadowDirty = true;
  }

  /** The context is gone: frees the shadow map now, while a lost context drops deletes silently. */
  lose() {
    this.sun?.shadow.map?.dispose();
    if (this.sun) this.sun.shadow.map = null;
    this.shadowDirty = true;
  }

  /** The sun casts the town's one shadow. */
  useSun(sun: THREE.DirectionalLight) {
    this.sun = sun;
    sun.shadow.bias = -0.0004;
    sun.shadow.normalBias = 0.04;
    Object.assign(sun.shadow.camera, { near: 20, far: 600 });
    this.setTier(this.tierName);
  }

  /** The shadow covers `radius` metres around `target`: the whole island from the city, the street up close. */
  fitShadow(target: THREE.Vector3, radius: number) {
    const s = this.sun;
    if (!s || (this.fit && this.fit.r === radius && this.fit.t.distanceTo(target) < radius * 0.25)) return;
    this.fit = { t: target.clone(), r: radius };
    Object.assign(s.shadow.camera, { left: -radius, right: radius, top: radius, bottom: -radius });
    s.shadow.camera.updateProjectionMatrix();
    this.aimed.set(0, 0, 0);
    this.shadowDirty = true;
  }

  /** The shadows are drawn again on the next frame. */
  invalidateShadow() {
    this.shadowDirty = true;
  }

  /** Sizes the canvas for a `w` x `h` point host. */
  resize(w: number, h: number) {
    this.renderer.setPixelRatio(pixelRatio(window.devicePixelRatio || 1, this.tier, w, h));
    this.renderer.setSize(w, h);
  }

  /** One frame: `before` draws into targets of its own, then the scene and `after` go to the canvas in one pass. */
  render(scene: THREE.Scene, camera: THREE.Camera, sunDir: THREE.Vector3, before?: () => void, after?: () => void) {
    const r = this.renderer;
    r.info.reset();
    const s = this.sun;
    if (s && this.fit && (this.aimed.lengthSq() === 0 || sunDir.angleTo(this.aimed) > 0.01)) {
      this.aimed.copy(sunDir);
      s.position.copy(sunDir).multiplyScalar(220).add(this.fit.t);
      s.target.position.copy(this.fit.t);
      s.target.updateMatrixWorld();
      this.shadowDirty = true;
    }
    if (this.tier.shadow && this.shadowDirty) {
      r.shadowMap.needsUpdate = true;
      this.shadowDirty = false;
      this.shadowUpdates++;
    }
    // a tile GPU stores the canvas when another target is bound: off-screen passes go first, never in between
    before?.();
    r.render(scene, camera);
    after?.();
  }

  /** The page closes: the context goes now, not when the collector gets to it (WebKit keeps 16 at most). */
  dispose() {
    this.renderer.dispose();
    this.renderer.forceContextLoss();
    this.renderer.domElement.remove();
  }
}
