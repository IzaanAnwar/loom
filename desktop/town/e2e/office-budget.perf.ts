import { expect, test, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';

// The office's idle budgets, like the town's (`budget.perf.ts`): at rest it asks for no animation frame, draws
// nothing, reads loom's feed at most twice a minute and leaves WebKit's processes near idle. Then 20 visits in
// and out of the office on a lent renderer, which must come back unharmed with no GL objects left behind.
const OUT = process.env.OFFICE_SHOTS ?? 'shots/office';
mkdirSync(OUT, { recursive: true });

export const OFFICE_BUDGET = {
  restRaf: 0,
  restFrames: 0,
  restDrawCalls: 0,
  /** WebKit's processes at rest, in percent of one core. */
  restCpuPct: 1,
  readsPerMin: 2,
  dpr: 1.5,
  /** Gentle life, nothing else moving. */
  ambientFps: 30,
};

const REST_CPU_MS = 10_000;
/** Gentle life runs 20 s after the last input; rest is measured from 2 s after it ends. */
const SETTLE_MS = 2_000;
const VISITS = 20;

interface Meter {
  frames: { at: number; calls: number }[];
  calls(): number;
  ticking(on: boolean): void;
  canvas(): { w: number; h: number; antialias: boolean } | null;
}

/** CPU seconds used so far by Playwright's WebKit processes (web content, GPU, networking). */
function webkitCpuSecs(): number {
  const ps = execFileSync('ps', ['-A', '-o', 'time=,command='], { encoding: 'utf8' });
  let secs = 0;
  for (const l of ps.split('\n')) {
    if (!l.includes('ms-playwright') || !/WebKit|WebContent|GPU/.test(l)) continue;
    const t = l.trim().split(/\s+/)[0].split(':').map(Number);
    secs += t.reduce((a, v) => a * 60 + v, 0);
  }
  return secs;
}

/** Counts every requestAnimationFrame the page asks for, from before its first script. */
function countRaf(page: Page) {
  return page.addInitScript(() => {
    const w = window as unknown as { rafAsked: number };
    w.rafAsked = 0;
    const raf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = (cb) => {
      w.rafAsked++;
      return raf(cb);
    };
  });
}

/** Counts live WebGL objects by kind (created less deleted), from before the first context. */
function countGlObjects(page: Page) {
  return page.addInitScript(() => {
    const live: Record<string, number> = {};
    (window as unknown as { glLive: Record<string, number> }).glLive = live;
    const P = WebGL2RenderingContext.prototype as unknown as Record<string, (...a: unknown[]) => unknown>;
    for (const kind of ['Buffer', 'Texture', 'Framebuffer', 'Renderbuffer', 'Program', 'Shader', 'VertexArray', 'Query', 'Sampler']) {
      live[kind] = 0;
      for (const [name, d] of [[`create${kind}`, 1], [`delete${kind}`, -1]] as const) {
        const orig = P[name];
        if (!orig) continue;
        P[name] = function (this: unknown, ...a: unknown[]) {
          // deleting null or a deleted object frees nothing
          if (d < 0 && !a[0]) return orig.apply(this, a);
          live[kind] += d;
          return orig.apply(this, a);
        };
      }
    }
  });
}

const office = (page: Page) => page.evaluate(() => {
  const o = (window as any).officePage.scene3d;
  return { drawn: o.drawn as number, mode: o.frames.mode as string, waiting: o.frames.waiting as boolean, shadows: o.stage.shadowUpdates as number };
});

const feedReads = (page: Page, from: number) =>
  page.evaluate((from) => ((window as any).bridgeLog as { op: string; at: number }[]).filter((c) => c.at >= from && (c.op === 'room.events' || c.op === 'room.snapshot')).length, from);

test('office at rest: no frames, no draws, idle CPU, few reads', async ({ page, browserName }) => {
  test.setTimeout(120_000);
  await countRaf(page);
  await page.goto('/harness.html?page=office&fixture=six&theme=light&live=1&meter=1');
  await expect(page.locator('.office[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  const canvas = page.locator('canvas.office-canvas');
  const box = (await canvas.boundingBox())!;
  const dpr = await canvas.evaluate((c: HTMLCanvasElement) => c.width / c.clientWidth);
  const readyAt = await page.evaluate(() => performance.now());

  // gentle life after an input, once the intro flight has landed
  await page.waitForTimeout(3_000);
  await page.mouse.move(box.x + 20, box.y + box.height - 20);
  await page.waitForTimeout(300);
  const life0 = await office(page);
  await page.waitForTimeout(3_000);
  const life1 = await office(page);
  const ambientFps = (life1.drawn - life0.drawn) / 3;
  // gentle life moves no one: the shadow map is not drawn again
  const lifeShadows = life1.shadows - life0.shadows;

  // rest: gentle life ends 20 s after the input, then two more seconds
  await expect.poll(async () => (await office(page)).mode, { timeout: 30_000, intervals: [500] }).toBe('rest');
  await page.waitForTimeout(SETTLE_MS);
  const before = await page.evaluate(() => {
    const m = (window as unknown as { gpuMeter: Meter }).gpuMeter;
    // the meter's own frame loop stops, so the frames and the CPU are the page's alone
    m.ticking(false);
    return { calls: m.calls(), raf: (window as any).rafAsked as number, drawn: (window as any).officePage.scene3d.drawn as number };
  });
  const cpu0 = browserName === 'webkit' ? webkitCpuSecs() : 0;
  const t0 = Date.now();
  await page.waitForTimeout(REST_CPU_MS);
  const restCpu = browserName === 'webkit' ? ((webkitCpuSecs() - cpu0) / ((Date.now() - t0) / 1000)) * 100 : null;
  const after = await page.evaluate(() => {
    const m = (window as unknown as { gpuMeter: Meter }).gpuMeter;
    const out = { calls: m.calls(), raf: (window as any).rafAsked as number, drawn: (window as any).officePage.scene3d.drawn as number, canvas: m.canvas() };
    m.ticking(true);
    return out;
  });
  const now = await page.evaluate(() => performance.now());
  // reads after the first load, over the whole quiet stretch (no wake came from the fake)
  const quietFrom = readyAt + 1_000;
  const reads = await feedReads(page, quietFrom);
  const readsPerMin = reads / ((now - quietFrom) / 60_000);

  const report = {
    browser: browserName,
    page: 'harness.html?page=office&fixture=six&live=1',
    dpr: +dpr.toFixed(2),
    antialias: after.canvas?.antialias ?? null,
    ambient_fps: +ambientFps.toFixed(1),
    life_shadow_maps: lifeShadows,
    rest_secs: REST_CPU_MS / 1000,
    rest_raf: after.raf - before.raf,
    rest_frames: after.drawn - before.drawn,
    rest_draw_calls: after.calls - before.calls,
    rest_cpu_pct: restCpu === null ? null : +restCpu.toFixed(2),
    quiet_secs: +((now - quietFrom) / 1000).toFixed(1),
    quiet_reads: reads,
    reads_per_min: +readsPerMin.toFixed(2),
    budget: OFFICE_BUDGET,
  };
  writeFileSync(`${OUT}/office-budget-rest-${browserName}.json`, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report));

  expect(report.dpr).toBeLessThanOrEqual(OFFICE_BUDGET.dpr);
  expect(report.antialias).toBe(false);
  expect(report.rest_raf).toBe(OFFICE_BUDGET.restRaf);
  expect(report.rest_frames).toBe(OFFICE_BUDGET.restFrames);
  expect(report.rest_draw_calls).toBe(OFFICE_BUDGET.restDrawCalls);
  if (restCpu !== null) expect(report.rest_cpu_pct!).toBeLessThanOrEqual(OFFICE_BUDGET.restCpuPct);
  expect(report.reads_per_min).toBeLessThanOrEqual(OFFICE_BUDGET.readsPerMin);
  // gentle life, where the window has focus, is no faster than 30 fps (one frame of slack for timer jitter)
  expect(report.ambient_fps).toBeLessThanOrEqual(OFFICE_BUDGET.ambientFps + 1);
  expect(report.life_shadow_maps).toBe(0);
});

test(`${VISITS} visits on a lent renderer: no context loss, no GL objects left behind`, async ({ page, browserName }) => {
  test.setTimeout(180_000);
  await countGlObjects(page);
  await page.goto('/harness.html?page=office&fixture=six&theme=light&live=1&lend=1');
  await page.waitForFunction(() => !!(window as any).visits);
  await page.evaluate(() => {
    const w = window as any;
    w.contextLost = 0;
    w.visits.renderer.domElement.addEventListener('webglcontextlost', () => w.contextLost++);
  });
  const lentState = await page.evaluate(() => (window as any).visits.state());
  const live: Record<string, number>[] = [];
  for (let i = 0; i < VISITS; i++) {
    await page.evaluate(() => (window as any).visits.enter());
    // a helper arrives and the room is read again while inside
    await page.evaluate((i) => (window as any).fakeRoom.push({ kind: 'run.started', who: `Kai/builder-v${i}` }), i);
    await page.waitForTimeout(600);
    const inside = await page.evaluate(() => (window as any).visits.renderer.getPixelRatio() as number);
    expect(inside).toBe(1.25);
    await page.evaluate(() => (window as any).visits.leave());
    live.push(await page.evaluate(() => ({ ...(window as any).glLive })));
    expect(await page.evaluate(() => (window as any).visits.state())).toEqual(lentState);
  }
  const lost = await page.evaluate(() => (window as any).contextLost as number);
  const report = { browser: browserName, visits: VISITS, context_lost: lost, after_visit_2: live[1], after_visit_last: live[VISITS - 1], lent_state: lentState };
  writeFileSync(`${OUT}/office-budget-visits-${browserName}.json`, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report));
  expect(lost).toBe(0);
  expect(lentState.lost).toBe(false);
  // the first visits warm the renderer's own caches (the shadow pass's programs); after that nothing grows
  expect(live[VISITS - 1]).toEqual(live[1]);
});
