// A meter on the page's WebGL context, from outside the bundle under test: it counts the draw calls in each
// animation frame, which frames drew at all, and the bytes the page has allocated on the GPU (buffers, textures
// with every mip level, renderbuffers), less what it deleted. The canvas's own drawing buffer belongs to the
// browser and is not counted.

export interface GpuMeter {
  /** Bytes the page holds on the GPU now. */
  bytes(): number;
  /** Bytes by kind. */
  byKind(): { buffers: number; textures: number; renderbuffers: number };
  /** Draw calls in each frame that drew, with the frame's time. */
  frames: { at: number; calls: number }[];
  /** Draw calls since the meter was made, frames or not. */
  calls(): number;
  /** Stops or restarts the meter's own frame loop, so a CPU reading at rest is the page's alone. */
  ticking(on: boolean): void;
  /** The context's drawing-buffer size in device pixels and its antialiasing. */
  canvas(): { w: number; h: number; antialias: boolean } | null;
}

/** Bytes a texel of each sized internal format takes. */
const BPP: Record<number, number> = {
  0x8058: 4, // RGBA8
  0x8c43: 4, // SRGB8_ALPHA8
  0x8051: 3, // RGB8
  0x881a: 8, // RGBA16F
  0x8814: 16, // RGBA32F
  0x822d: 2, // R16F
  0x822e: 4, // R32F
  0x8229: 1, // R8
  0x81a5: 2, // DEPTH_COMPONENT16
  0x81a6: 4, // DEPTH_COMPONENT24
  0x8cac: 4, // DEPTH_COMPONENT32F
  0x88f0: 4, // DEPTH24_STENCIL8
  0x8cad: 8, // DEPTH32F_STENCIL8
  0x1908: 4, // RGBA (unsized)
  0x1907: 3, // RGB (unsized)
  0x1902: 4, // DEPTH_COMPONENT (unsized)
};
const TYPE_BYTES: Record<number, number> = { 0x1401: 1, 0x1406: 4, 0x140b: 2, 0x8d61: 2, 0x1405: 4, 0x1403: 2 };

export function installGpuMeter(win: Window & typeof globalThis): GpuMeter {
  const buffers = new Map<WebGLBuffer, number>();
  const textures = new Map<WebGLTexture, Map<string, number>>();
  const renderbuffers = new Map<WebGLRenderbuffer, number>();
  const bound = new WeakMap<WebGL2RenderingContext, { buffer: Map<number, WebGLBuffer | null>; texture: Map<number, WebGLTexture | null>; unit: number; units: Map<number, Map<number, WebGLTexture | null>>; rb: WebGLRenderbuffer | null }>();
  const frames: { at: number; calls: number }[] = [];
  let calls = 0;
  let ctx: WebGL2RenderingContext | null = null;
  const state = (gl: WebGL2RenderingContext) => {
    let s = bound.get(gl);
    if (!s) bound.set(gl, (s = { buffer: new Map(), texture: new Map(), unit: 0, units: new Map(), rb: null }));
    return s;
  };
  const boundTexture = (gl: WebGL2RenderingContext, target: number) => {
    // cube faces are stored on the cube map binding
    const t = target >= 0x8515 && target <= 0x851a ? 0x8513 : target;
    return state(gl).units.get(state(gl).unit)?.get(t) ?? null;
  };
  const level = (gl: WebGL2RenderingContext, target: number, lvl: number, bytes: number) => {
    const tex = boundTexture(gl, target);
    if (!tex) return;
    let m = textures.get(tex);
    if (!m) textures.set(tex, (m = new Map()));
    m.set(`${target}:${lvl}`, bytes);
  };
  const P = win.WebGL2RenderingContext.prototype as unknown as Record<string, (...a: unknown[]) => unknown>;
  const wrap = (name: string, fn: (gl: WebGL2RenderingContext, a: unknown[]) => void) => {
    const orig = P[name];
    if (!orig) return;
    P[name] = function (this: WebGL2RenderingContext, ...a: unknown[]) {
      ctx = this;
      fn(this, a);
      return orig.apply(this, a);
    };
  };
  for (const d of ['drawArrays', 'drawElements', 'drawArraysInstanced', 'drawElementsInstanced', 'drawRangeElements']) wrap(d, () => calls++);
  wrap('bindBuffer', (gl, [t, b]) => state(gl).buffer.set(t as number, b as WebGLBuffer | null));
  wrap('bufferData', (gl, [t, data]) => {
    const b = state(gl).buffer.get(t as number);
    if (b) buffers.set(b, typeof data === 'number' ? data : ((data as ArrayBufferView | null)?.byteLength ?? 0));
  });
  wrap('deleteBuffer', (_gl, [b]) => buffers.delete(b as WebGLBuffer));
  wrap('activeTexture', (gl, [u]) => (state(gl).unit = (u as number) - 0x84c0));
  wrap('bindTexture', (gl, [t, tex]) => {
    const s = state(gl);
    let m = s.units.get(s.unit);
    if (!m) s.units.set(s.unit, (m = new Map()));
    m.set(t as number, tex as WebGLTexture | null);
  });
  wrap('texStorage2D', (gl, [t, levels, fmt, w, h]) => {
    const faces = t === 0x8513 ? 6 : 1;
    for (let l = 0; l < (levels as number); l++) level(gl, t as number, l, Math.max(1, (w as number) >> l) * Math.max(1, (h as number) >> l) * (BPP[fmt as number] ?? 4) * faces);
  });
  wrap('texStorage3D', (gl, [t, levels, fmt, w, h, d]) => {
    for (let l = 0; l < (levels as number); l++) level(gl, t as number, l, Math.max(1, (w as number) >> l) * Math.max(1, (h as number) >> l) * (d as number) * (BPP[fmt as number] ?? 4));
  });
  wrap('texImage2D', (gl, a) => {
    const [t, lvl, fmt] = a as number[];
    let w: number, h: number, type: number;
    if (a.length >= 8) {
      w = a[3] as number;
      h = a[4] as number;
      type = a[7] as number;
    } else {
      const src = a[5] as { width?: number; height?: number; videoWidth?: number };
      w = src?.width ?? 0;
      h = src?.height ?? 0;
      type = a[4] as number;
    }
    const bpp = BPP[fmt] ?? 4;
    level(gl, t, lvl, w * h * (bpp === 4 && TYPE_BYTES[type] === 4 && fmt === 0x1908 ? 16 : bpp));
  });
  wrap('generateMipmap', (gl, [t]) => {
    const tex = boundTexture(gl, t as number);
    const m = tex && textures.get(tex);
    const base = m?.get(`${t}:0`);
    // the chain below level 0 adds a third
    if (base) m!.set(`${t}:mips`, Math.round(base / 3));
  });
  wrap('deleteTexture', (_gl, [tex]) => textures.delete(tex as WebGLTexture));
  wrap('bindRenderbuffer', (gl, [, rb]) => (state(gl).rb = rb as WebGLRenderbuffer | null));
  wrap('renderbufferStorage', (gl, [, fmt, w, h]) => {
    const rb = state(gl).rb;
    if (rb) renderbuffers.set(rb, (w as number) * (h as number) * (BPP[fmt as number] ?? 4));
  });
  wrap('renderbufferStorageMultisample', (gl, [, samples, fmt, w, h]) => {
    const rb = state(gl).rb;
    if (rb) renderbuffers.set(rb, (w as number) * (h as number) * (BPP[fmt as number] ?? 4) * Math.max(1, samples as number));
  });
  wrap('deleteRenderbuffer', (_gl, [rb]) => renderbuffers.delete(rb as WebGLRenderbuffer));
  // a frame drew if any draw call ran between two animation frames
  const raf = win.requestAnimationFrame.bind(win);
  let on = true;
  let total = 0;
  const tick = (at: number) => {
    if (calls) frames.push({ at, calls });
    total += calls;
    calls = 0;
    if (on) raf(tick);
  };
  raf(tick);
  const sum = (m: Map<unknown, number>) => [...m.values()].reduce((a, b) => a + b, 0);
  const byKind = () => ({ buffers: sum(buffers), textures: [...textures.values()].reduce((n, m) => n + sum(m), 0), renderbuffers: sum(renderbuffers) });
  return {
    frames,
    calls: () => total + calls,
    ticking: (next: boolean) => {
      if (next && !on) raf(tick);
      on = next;
    },
    byKind,
    bytes: () => {
      const k = byKind();
      return k.buffers + k.textures + k.renderbuffers;
    },
    canvas: () => (ctx ? { w: ctx.drawingBufferWidth, h: ctx.drawingBufferHeight, antialias: !!ctx.getContextAttributes()?.antialias } : null),
  };
}
