import { expect, test, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';

// The town's budgets, on the app's own page (`app.html`: `src/main.ts` as the app loads it, over a fake bridge)
// with 200 residents. Each is a failing check, measured from outside the bundle: draw calls and drawn frames by a
// meter on the WebGL context, GPU bytes by the buffers, textures and renderbuffers it allocated, the web
// process's memory by macOS's footprint (WebKit), the JS heap by the inspector (Chrome; WebKit has no API).
const OUT = process.env.OFFICE_SHOTS ?? 'shots/town';
mkdirSync(OUT, { recursive: true   });
const N = Number(process.env.TOWN_RESIDENTS ?? 200);
const MOVE_SECS = Number(process.env.OFFICE_PERF_SECS ?? 10);

export const BUDGET = {
  webContentMB: 250,
  gpuMB: 96,
  jsHeapMB: 80,
  drawCalls: 250,
  /** Frames drawn in 3 s, from 2 s after the town comes to rest. */
  restFrames: 0,
  /** Ambient motion (typing, breathing) only, nothing else moving. */
  ambientFps: 30,
  dpr: 1.5,
  /** The browser's processes at rest, WebKit only (Chrome's are not told apart from the test's). */
  restCpuPct: 1,
  /** Median time between two frames drawn back to back while the camera moves. */
  movingGapMs: 20,
};

const REST_CPU_MS = 10_000;

function gapMedian(gaps: number[]) {
  // gaps over 100 ms are the rests between moves, not frames of a move
  const s = gaps.filter((g) => g < 100).sort((a, b) => a - b);
  return s.length ? s[Math.floor(s.length / 2)] : Infinity;
}

const MB = 1024 * 1024;

interface Meter {
  frames: { at: number; calls: number }[];
  calls(): number;
  ticking(on: boolean): void;
  bytes(): number;
  byKind(): { buffers: number; textures: number; renderbuffers: number };
  canvas(): { w: number; h: number; antialias: boolean } | null;
}

/** Frames the page drew in the next `ms`, and their draw calls. */
async function framesOver(page: Page, ms: number) {
  return page.evaluate(
    (ms) =>
      new Promise<{ frames: number; calls: number[]; gaps: number[]; secs: number }>((resolve) => {
        const m = (window as unknown as { gpuMeter: Meter }).gpuMeter;
        const from = m.frames.length,
          t0 = performance.now();
        const done = () => {
          const f = m.frames.slice(from);
          const gaps = f.slice(1).map((x, i) => x.at - f[i].at);
          resolve({ frames: f.length, calls: f.map((x) => x.calls), gaps, secs: (performance.now() - t0) / 1000 });
        };
        setTimeout(done, ms);
      }),
    ms,
  );
}

/** The largest footprint among Playwright's WebKit web processes, in bytes (one page is open). */
function webContentFootprint(): { bytes: number; pids: number[] } {
  const ps = execFileSync('ps', ['-A', '-o', 'pid=,command='], { encoding: 'utf8'   });
  const pids = ps
    .split('\n')
    .filter((l) => l.includes('ms-playwright') && l.includes('WebContent'))
    .map((l) => Number(l.trim().split(/\s+/)[0]));
  let bytes = 0;
  for (const pid of pids) {
    const out = execFileSync('footprint', [String(pid)], { encoding: 'utf8'   });
    const m = /Footprint: ([\d.]+) (KB|MB|GB)/.exec(out);
    if (m) bytes = Math.max(bytes, Number(m[1]) * { KB: 1024, MB: MB, GB: 1024 * MB }[m[2] as 'KB' | 'MB' | 'GB']);
  }
  return { bytes, pids };
}

/** CPU seconds used so far by Playwright's WebKit processes (web content, GPU, networking). */
function webkitCpuSecs(): number {
  const ps = execFileSync('ps', ['-A', '-o', 'time=,command='], { encoding: 'utf8'   });
  let secs = 0;
  for (const l of ps.split('\n')) {
    if (!l.includes('ms-playwright') || !/WebKit|WebContent|GPU/.test(l)) continue;
    const t = l.trim().split(/\s+/)[0].split(':').map(Number);
    secs += t.reduce((a, v) => a * 60 + v, 0);
  }
  return secs;
}

// the day at the default tier, and the costliest state: High at night, with its bloom
const CASES = [
  { name: 'day-balanced', query: 'hour=10.5&tier=balanced' },
  { name: 'night-high', query: 'hour=21.5&tier=high' },
];

for (const run of CASES)
test(`budgets: ${N} residents on the app's page, ${run.name}`, async ({ page, browserName }) => {
  test.setTimeout((MOVE_SECS + 90) * 1000);
  await page.goto(`/app.html?n=${N}&theme=light&${run.query}`);
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000   });
  const canvas = page.locator('canvas.town-canvas');
  const box = (await canvas.boundingBox())!;
  const dpr = await canvas.evaluate((c: HTMLCanvasElement) => c.width / c.clientWidth);

  // moving: the levels in turn and a wheel zoom, while residents change status three times a second
  await page.evaluate(() => {
    const w = window as unknown as { fakeTown: { push(ops: unknown[]): void }; trafficTimer: number };
    const statuses = ['busy', 'idle', 'waiting', 'resting'];
    let n = 0;
    w.trafficTimer = window.setInterval(() => w.fakeTown.push([{ op: 'res~', id: `s-${n++ % 60}`, f: { status: statuses[n % 4] } }]), 333);
  });
  const moving = framesOver(page, MOVE_SECS * 1000);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  for (let t = 0; t < MOVE_SECS; t += 2) {
    await page.keyboard.press(String(1 + ((t / 2) % 3)));
    for (let k = 0; k < 8; k++) await page.mouse.wheel(0, k < 4 ? -120 : 120);
    await page.waitForTimeout(1500);
  }
  const move = await moving;
  await page.evaluate(() => clearInterval((window as unknown as { trafficTimer: number }).trafficTimer));

  // at rest in the city: after the flight lands and two seconds pass, nothing draws
  await page.keyboard.press('1');
  await page.waitForTimeout(1500 + 2000);
  // the meter's own frame loop stops too, so the CPU and the draw calls are the page's alone
  const restCalls0 = await page.evaluate(() => {
    const m = (window as unknown as { gpuMeter: Meter }).gpuMeter;
    m.ticking(false);
    return m.calls();
  });
  const cpu0 = browserName === 'webkit' ? webkitCpuSecs() : 0;
  const t0 = Date.now();
  await page.waitForTimeout(REST_CPU_MS);
  const restCpu = browserName === 'webkit' ? ((webkitCpuSecs() - cpu0) / ((Date.now() - t0) / 1000)) * 100 : null;
  const restCalls = (await page.evaluate(() => {
    const m = (window as unknown as { gpuMeter: Meter }).gpuMeter;
    m.ticking(true);
    return m.calls();
  })) - restCalls0;
  const rest = await framesOver(page, 3000);

  // a street with full characters, nothing else moving: only the ambient beat draws
  await page.keyboard.press('3');
  await page.waitForTimeout(1500 + 2000);
  const ambient = await framesOver(page, 3000);

  const gpu = await page.evaluate(() => {
    const m = (window as unknown as { gpuMeter: Meter }).gpuMeter;
    return { total: m.bytes(), ...m.byKind(), canvas: m.canvas() };
  });
  let jsHeap: number | null = null;
  if (browserName === 'chromium') {
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('HeapProfiler.collectGarbage');
    jsHeap = (await cdp.send('Runtime.getHeapUsage')).usedSize;
  }
  const web = browserName === 'webkit' ? webContentFootprint() : null;
  const sorted = [...move.calls].sort((a, b) => a - b);
  // the browser's own drawing buffer: 4 bytes of colour and 4 of depth-stencil a pixel, times 4 samples when
  // antialiased, plus the resolved colour; reported, not budgeted (it belongs to the window)
  const c = gpu.canvas;
  const canvasMB = c ? (c.w * c.h * (8 * (c.antialias ? 4 : 1) + 4)) / MB : null;
  const report = {
    residents: N,
    case: run.name,
    browser: browserName,
    tier: await page.evaluate(() => document.querySelector('.town')?.getAttribute('data-tier')),
    page: 'app.html (src/main.ts over a fake bridge)',
    dpr: +dpr.toFixed(2),
    moving_secs: +move.secs.toFixed(1),
    moving_frames: move.frames,
    // between two frames drawn back to back while the camera moves: a display frame at 60 Hz is 16.7 ms
    moving_gap_median_ms: +gapMedian(move.gaps).toFixed(1),
    draw_calls_median: sorted[Math.floor(sorted.length / 2)],
    draw_calls_max: sorted[sorted.length - 1],
    rest_frames_3s: rest.frames,
    // ps reports CPU time in hundredths of a second, so over 10 s this reads to 0.1%
    rest_cpu_pct: restCpu === null ? null : +restCpu.toFixed(2),
    rest_cpu_secs: REST_CPU_MS / 1000,
    rest_draw_calls: restCalls,
    ambient_fps: +(ambient.frames / ambient.secs).toFixed(1),
    gpu_mb: +(gpu.total / MB).toFixed(1),
    gpu_buffers_mb: +(gpu.buffers / MB).toFixed(1),
    gpu_textures_mb: +(gpu.textures / MB).toFixed(1),
    gpu_renderbuffers_mb: +(gpu.renderbuffers / MB).toFixed(1),
    canvas_buffer_mb: canvasMB === null ? null : +canvasMB.toFixed(1),
    js_heap_mb: jsHeap === null ? null : +(jsHeap / MB).toFixed(1),
    web_content_mb: web ? +(web.bytes / MB).toFixed(1) : null,
    web_content_processes: web?.pids.length ?? null,
    budget: BUDGET,
  };
  writeFileSync(`${OUT}/budget-${N}-${run.name}-${browserName}.json`, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report));

  expect(report.dpr).toBeLessThanOrEqual(BUDGET.dpr);
  expect(move.frames).toBeGreaterThan(MOVE_SECS * 5);
  expect(report.moving_gap_median_ms).toBeLessThan(BUDGET.movingGapMs);
  expect(report.rest_draw_calls).toBe(0);
  if (restCpu !== null) expect(report.rest_cpu_pct!).toBeLessThan(BUDGET.restCpuPct);
  expect(report.draw_calls_max).toBeLessThan(BUDGET.drawCalls);
  expect(report.rest_frames_3s).toBeLessThanOrEqual(BUDGET.restFrames);
  // it does animate, at no more than the ambient rate (one frame of slack for timer jitter)
  expect(ambient.frames).toBeGreaterThan(10);
  expect(report.ambient_fps).toBeLessThanOrEqual(BUDGET.ambientFps + 1);
  expect(report.gpu_mb).toBeLessThan(BUDGET.gpuMB);
  if (jsHeap !== null) expect(report.js_heap_mb!).toBeLessThan(BUDGET.jsHeapMB);
  if (web) {
    expect(web.pids.length).toBeGreaterThan(0);
    expect(report.web_content_mb!).toBeLessThan(BUDGET.webContentMB);
  }
});
