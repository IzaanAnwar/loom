// The office's test page (`harness.html?page=office`): the office over a fake bridge. Query keys: `fixture=six|twenty`,
// `at=<secs>` (a frozen frame), `live=1` (loom's feed instead of a played room), `theme`, `rm=1`, `old=1`,
// `meter=1` (a GPU meter on the context, from before the first frame) and `lend=1`: a renderer standing in for the
// town's, which `window.visits` lends to the office on each `enter()` and takes back on `leave()`.
import * as THREE from 'three';
import { OfficePage } from '../src/page';
import { bridgeTransport } from '../src/transport';
import { installFakeBridge } from './fake-bridge';
import { fixtureNamed, playerOf } from './fixture';
import { installGpuMeter } from './gpu-meter';

/** The pixel ratio the stand-in town lends at. */
const LENT_RATIO = 1.25;

interface OfficeWindow {
  officePage?: OfficePage;
  opened?: string;
  gpuMeter?: unknown;
  visits?: Visits;
}

/** The stand-in town: its renderer, set up as the town's is, and one frame of its own scene. */
function standInTown(target: HTMLElement) {
  const renderer = new THREE.WebGLRenderer({ antialias: false, alpha: false, stencil: true, powerPreference: 'default' });
  renderer.setClearColor(0x88b0c8, 1);
  renderer.info.autoReset = false;
  Object.assign(renderer.shadowMap, { enabled: true, type: THREE.PCFShadowMap, autoUpdate: false });
  renderer.toneMapping = THREE.NoToneMapping;
  renderer.domElement.className = 'town-canvas';
  renderer.domElement.style.touchAction = 'none';
  // the town draws at its own ratio; the office is lent another, so a ratio not handed back shows
  renderer.setPixelRatio(1);
  renderer.setSize(target.clientWidth || 1, target.clientHeight || 1);
  target.appendChild(renderer.domElement);
  const scene = new THREE.Scene();
  const box = new THREE.Mesh(new THREE.BoxGeometry(1, 1, 1), new THREE.MeshBasicMaterial({ color: '#4a8' }));
  scene.add(box);
  const camera = new THREE.PerspectiveCamera(40, 1.6, 0.1, 100);
  camera.position.set(2, 2, 3);
  camera.lookAt(0, 0, 0);
  const draw = () => renderer.render(scene, camera);
  draw();
  return { renderer, draw };
}

/** Visits into the office with the stand-in town's renderer, for the lending checks. */
export interface Visits {
  renderer: THREE.WebGLRenderer;
  enter(): Promise<void>;
  leave(): void;
  /** The renderer state the office must hand back. */
  state(): Record<string, unknown>;
}

function visitsOver(target: HTMLElement, open: (host: HTMLElement, renderer: THREE.WebGLRenderer) => OfficePage): Visits {
  const town = standInTown(target);
  const r = town.renderer;
  let page: OfficePage | null = null;
  let host: HTMLElement | null = null;
  return {
    renderer: r,
    async enter() {
      host = document.createElement('div');
      host.className = 'inside';
      host.style.cssText = 'position:absolute;inset:0';
      target.appendChild(host);
      // as the town's lend does: the canvas goes into the office's host
      host.appendChild(r.domElement);
      page = open(host, r);
      const el = page.el;
      await new Promise<void>((resolve) => {
        const check = () => (el.dataset.ready === 'true' ? resolve() : requestAnimationFrame(check));
        check();
      });
    },
    leave() {
      page?.destroy();
      host?.remove();
      page = host = null;
      // as the town's reclaim does: the canvas comes home and the town draws once
      target.appendChild(r.domElement);
      town.draw();
    },
    state: () => ({
      shadow: [r.shadowMap.enabled, r.shadowMap.type, r.shadowMap.autoUpdate],
      toneMapping: r.toneMapping,
      exposure: r.toneMappingExposure,
      colorSpace: r.outputColorSpace,
      clear: [r.getClearColor(new THREE.Color()).getHexString(), r.getClearAlpha()],
      ratio: r.getPixelRatio(),
      size: r.getSize(new THREE.Vector2()).toArray(),
      autoClear: r.autoClear,
      autoReset: r.info.autoReset,
      className: r.domElement.className,
      style: r.domElement.style.cssText,
      lost: r.getContext().isContextLost(),
    }),
  };
}

export function officeHarness(q: URLSearchParams, target: HTMLElement) {
  const w = window as unknown as OfficeWindow;
  if (q.get('meter') === '1') w.gpuMeter = installGpuMeter(window);
  const fixture = fixtureNamed(q.get('fixture') ?? 'six')!;
  installFakeBridge(window, fixture.snapshot, q.get('old') === '1');
  const at = q.get('at');
  const transport = bridgeTransport();
  const open = (host: HTMLElement, renderer?: THREE.WebGLRenderer) =>
    (w.officePage = new OfficePage(host, {
      transport,
      player: q.get('live') === '1' ? undefined : playerOf(fixture),
      // late afternoon, so every run draws the same light
      hour: 16.8,
      night: q.get('theme') === 'dark',
      reduced: q.get('rm') === '1',
      frozenAt: at === null ? undefined : Number(at),
      capture: true,
      gl: renderer ? { renderer, pixelRatio: LENT_RATIO } : undefined,
      onopen: (m) => (w.opened = m.handle),
    }));
  if (q.get('lend') === '1') w.visits = visitsOver(target, open);
  else open(target);
}
