// Pointer and keyboard input on the office: hover outlines a roommate, a click opens its panel, a drag of 5 px
// picks it up and carries it, a double-click flies the camera to it. Orbit, pan and zoom stay with OrbitControls.
import type { Arrow } from './drag';
import type { Office } from './office';

/** A press becomes a drag after this many pixels. */
const DRAG_PX = 5;
const ARROWS = new Set(['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown']);

export function bindInput(office: Office, onOpen: (handle: string | null) => void): () => void {
  const stage = office.stage;
  const canvas = stage.renderer.domElement;
  let pending: { handle: string; x: number; y: number } | null = null;

  const down = (e: PointerEvent) => {
    stage.cancelCamera();
    if (e.button !== 0) return;
    const hit = stage.pick(e.clientX, e.clientY);
    if (!hit) return;
    stage.controls.enabled = false;
    pending = { handle: hit, x: e.clientX, y: e.clientY };
  };
  const move = (e: PointerEvent) => {
    if (pending && !office.carrying && Math.hypot(e.clientX - pending.x, e.clientY - pending.y) > DRAG_PX) {
      if (office.pickUp(pending.handle)) canvas.style.cursor = 'grabbing';
    }
    if (office.carrying) {
      const p = stage.floorAt(e.clientX, e.clientY);
      if (p) office.carryOver(p);
      return;
    }
    if (pending || e.target !== canvas) return;
    const hit = stage.pick(e.clientX, e.clientY);
    office.hover(hit);
    canvas.style.cursor = hit ? 'grab' : '';
  };
  const up = () => {
    if (office.carrying) office.drop();
    else if (pending) {
      office.select(pending.handle);
      onOpen(stage.leadHandle(pending.handle));
    }
    pending = null;
    stage.controls.enabled = true;
    canvas.style.cursor = '';
  };
  const dbl = (e: MouseEvent) => {
    const hit = stage.pick(e.clientX, e.clientY);
    if (hit) office.focus(hit);
  };
  const wheel = () => stage.cancelCamera();
  const leave = () => office.hover(null);
  // a gesture the system took away, or the window losing focus, puts a carried roommate back
  const lost = () => {
    if (office.carrying) office.cancel();
    pending = null;
    stage.controls.enabled = true;
    canvas.style.cursor = '';
  };
  const key = (e: KeyboardEvent) => {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
    if (e.key === 'Escape') {
      if (office.carrying) office.cancel();
      else {
        office.select(null);
        onOpen(null);
      }
      return;
    }
    if (ARROWS.has(e.key) && office.arrow(e.key as Arrow)) {
      e.preventDefault();
      return;
    }
    if ((e.key === 'Enter' || e.key === ' ') && office.carrying) {
      e.preventDefault();
      office.drop();
      return;
    }
    if (e.key === '0') office.fit();
    if (e.key === 'h' && !e.metaKey && !e.ctrlKey) office.toggleStats();
  };
  const resize = () => stage.resize();

  canvas.addEventListener('pointerdown', down, { capture: true });
  canvas.addEventListener('dblclick', dbl);
  canvas.addEventListener('wheel', wheel, { passive: true });
  canvas.addEventListener('pointerleave', leave);
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
  window.addEventListener('pointercancel', lost);
  window.addEventListener('blur', lost);
  office.host.addEventListener('keydown', key);
  const ro = new ResizeObserver(resize);
  ro.observe(office.host);
  return () => {
    canvas.removeEventListener('pointerdown', down, { capture: true });
    canvas.removeEventListener('dblclick', dbl);
    canvas.removeEventListener('wheel', wheel);
    canvas.removeEventListener('pointerleave', leave);
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    window.removeEventListener('pointercancel', lost);
    window.removeEventListener('blur', lost);
    office.host.removeEventListener('keydown', key);
    ro.disconnect();
  };
}
