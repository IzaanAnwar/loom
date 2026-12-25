// The office's WebGL renderer: its own on a test page, or the town's, lent while the office shows. A lent renderer
// goes back as it came: the state the office changed is restored, and it is never disposed.
import * as THREE from 'three';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';

/** A Retina screen draws at 1.5 device pixels per point, not 2. */
export const MAX_PIXEL_RATIO = 1.5;

/** A renderer the office may draw with, and the pixel ratio to draw at. */
export interface LentGl {
  renderer: THREE.WebGLRenderer;
  pixelRatio: number;
}

export interface Gl extends LentGl {
  /** Lets go of the renderer: an own one loses its context, a lent one gets its state back. */
  release(): void;
}

export const defaultPixelRatio = () => Math.min(window.devicePixelRatio || 1, MAX_PIXEL_RATIO);

/** A renderer of the office's own: no MSAA, no high-power GPU request. */
export function ownGl(capture: boolean): Gl {
  const renderer = new THREE.WebGLRenderer({ antialias: false, preserveDrawingBuffer: capture, powerPreference: 'default' });
  return {
    renderer,
    pixelRatio: defaultPixelRatio(),
    release() {
      renderer.forceContextLoss();
      renderer.dispose();
      renderer.domElement.remove();
    },
  };
}

/** Takes a lent renderer and notes what the office may change, so `release` puts it back. */
export function borrowGl(lent: LentGl): Gl {
  const r = lent.renderer;
  const canvas = r.domElement;
  const shadow = { enabled: r.shadowMap.enabled, type: r.shadowMap.type, autoUpdate: r.shadowMap.autoUpdate };
  const look = { toneMapping: r.toneMapping, exposure: r.toneMappingExposure, colorSpace: r.outputColorSpace, autoClear: r.autoClear };
  const clear = { color: r.getClearColor(new THREE.Color()), alpha: r.getClearAlpha() };
  const size = { ratio: r.getPixelRatio(), wh: r.getSize(new THREE.Vector2()) };
  const dom = { className: canvas.className, style: canvas.style.cssText, parent: canvas.parentNode, next: canvas.nextSibling };
  return {
    renderer: r,
    pixelRatio: lent.pixelRatio,
    release() {
      Object.assign(r.shadowMap, shadow, { needsUpdate: true });
      r.toneMapping = look.toneMapping;
      r.toneMappingExposure = look.exposure;
      r.outputColorSpace = look.colorSpace;
      r.autoClear = look.autoClear;
      r.setClearColor(clear.color, clear.alpha);
      r.setRenderTarget(null);
      r.setPixelRatio(size.ratio);
      r.setSize(size.wh.x, size.wh.y);
      canvas.className = dom.className;
      canvas.style.cssText = dom.style;
      if (!dom.parent) return canvas.remove();
      dom.parent.insertBefore(canvas, dom.next?.parentNode === dom.parent ? dom.next : null);
    },
  };
}

/** The renderer state the office draws with; a lent renderer gets its own back on release. */
export function setupRenderer(r: THREE.WebGLRenderer, pixelRatio: number) {
  r.setPixelRatio(pixelRatio);
  // the shadow map is drawn only when something in it moved
  Object.assign(r.shadowMap, { enabled: true, type: THREE.PCFShadowMap, autoUpdate: false, needsUpdate: true });
  r.toneMapping = THREE.ACESFilmicToneMapping;
  r.outputColorSpace = THREE.SRGBColorSpace;
  r.autoClear = true;
  r.setRenderTarget(null);
  r.domElement.className = 'office-canvas';
}

/** The room's reflections, baked once; the generator and its scene are freed at once. */
export function bakeEnvironment(r: THREE.WebGLRenderer): THREE.WebGLRenderTarget {
  const pmrem = new THREE.PMREMGenerator(r);
  const room = new RoomEnvironment();
  const target = pmrem.fromScene(room, 0.04);
  // the scene's own dispose leaves its instanced boxes' matrix buffer behind
  room.traverse((o) => {
    if (o instanceof THREE.InstancedMesh) o.dispose();
  });
  room.dispose();
  pmrem.dispose();
  return target;
}
