// Idle measurements from outside the bundle: the GPU meter as an init script (for pages that are not built with
// it), when the page last drew, what it asks of the browser while at rest, and the CPU its web process uses.
import type { CDPSession, Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

interface Meter {
  frames: { at: number; calls: number }[];
  calls(): number;
  ticking(on: boolean): void;
}

/** `gpu-meter.ts` as a script that installs `window.gpuMeter` before the page's own scripts run. */
export function gpuMeterScript(): string {
  const source = readFileSync(new URL('./gpu-meter.ts', import.meta.url), 'utf8');
  const js = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText;
  return `(() => {\n${js.replace(/^export /gm, '')}\nwindow.gpuMeter = installGpuMeter(window);\n})();`;
}

/** Waits until the page has drawn nothing for `quietMs` (the opening flight has landed). */
export async function untilQuiet(page: Page, quietMs = 2000, timeoutMs = 60_000) {
  const t0 = Date.now();
  for (;;) {
    const since = await page.evaluate(() => {
      const f = (window as unknown as { gpuMeter: Meter }).gpuMeter.frames;
      return f.length ? performance.now() - f[f.length - 1].at : Infinity;
    });
    if (since >= quietMs) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`the page still drew ${Math.round(since)} ms ago after ${timeoutMs} ms`);
    await page.waitForTimeout(Math.max(100, quietMs - since));
  }
}

/** Starts counting what the page asks of the browser: the meter's own frame loop stops, so every animation-frame
 *  request and draw call from here on is the page's. `stop()` gives the counts and restarts the meter. */
export async function restCounter(page: Page) {
  await page.evaluate(() => {
    const w = window as unknown as { gpuMeter: Meter; restCount: { raf: number[]; calls0: number; undo(): void } };
    w.gpuMeter.ticking(false);
    const raf = window.requestAnimationFrame;
    const count = { raf: [] as number[], calls0: w.gpuMeter.calls(), undo: () => (window.requestAnimationFrame = raf) };
    window.requestAnimationFrame = (cb) => (count.raf.push(Date.now()), raf.call(window, cb));
    w.restCount = count;
  });
  return {
    stop: () =>
      page.evaluate(() => {
        const w = window as unknown as { gpuMeter: Meter; restCount: { raf: number[]; calls0: number; undo(): void } };
        const c = w.restCount;
        c.undo();
        const calls = w.gpuMeter.calls() - c.calls0;
        w.gpuMeter.ticking(true);
        // when each request came, by the wall clock, to set beside the core's log
        return { rafRequests: c.raf.length, rafAt: c.raf, drawCalls: calls };
      }),
  };
}

/** Frames the meter saw drawn in the next `ms`. */
export function framesOver(page: Page, ms: number) {
  return page.evaluate(
    (ms) =>
      new Promise<number>((done) => {
        const m = (window as unknown as { gpuMeter: Meter }).gpuMeter;
        const from = m.frames.length;
        setTimeout(() => done(m.frames.length - from), ms);
      }),
    ms,
  );
}

/** CPU seconds used so far by each of Playwright's WebKit processes (web content, GPU, networking), by pid. */
export function webkitCpuSecs(): Map<number, number> {
  const ps = execFileSync('ps', ['-A', '-o', 'pid=,time=,command='], { encoding: 'utf8' });
  const out = new Map<number, number>();
  for (const l of ps.split('\n')) {
    if (!l.includes('ms-playwright') || !/WebKit|WebContent|GPU/.test(l)) continue;
    const [pid, time] = l.trim().split(/\s+/);
    out.set(Number(pid), time.split(':').map(Number).reduce((a, v) => a * 60 + v, 0));
  }
  return out;
}

/** CPU seconds the processes alive at both readings used between them: one that came or went in between is
 *  another run's, not this page's. */
function cpuBetween(a: Map<number, number>, b: Map<number, number>): number {
  let secs = 0;
  for (const [pid, t] of b) if (a.has(pid)) secs += t - a.get(pid)!;
  return secs;
}

/** A CPU reading of the web view: WebKit's processes by `ps`, Chrome's page by its own task time. */
export async function cpuMeter(page: Page, browserName: string) {
  let cdp: CDPSession | null = null;
  const taskSecs = async () => {
    const { metrics } = await cdp!.send('Performance.getMetrics');
    return metrics.find((m) => m.name === 'TaskDuration')?.value ?? 0;
  };
  if (browserName === 'chromium') {
    cdp = await page.context().newCDPSession(page);
    await cdp.send('Performance.enable');
  }
  const ps0 = cdp ? null : webkitCpuSecs();
  const task0 = cdp ? await taskSecs() : 0;
  const used = async () => (cdp ? (await taskSecs()) - task0 : cpuBetween(ps0!, webkitCpuSecs()));
  const t0 = Date.now();
  return {
    /** Percent of one core since the meter started. */
    pct: async () => ((await used()) / ((Date.now() - t0) / 1000)) * 100,
    source: cdp ? 'chrome page task time (CDP)' : 'webkit processes (ps)',
  };
}

/** The most calls in any `windowMs` window, from their times. */
export function busiestWindow(times: number[], windowMs: number): number {
  let best = 0;
  for (let i = 0, j = 0; i < times.length; i++) {
    while (times[i] - times[j] >= windowMs) j++;
    best = Math.max(best, i - j + 1);
  }
  return best;
}

/** The shortest gap between two calls, from their times. */
export function shortestGap(times: number[]): number {
  let gap = Infinity;
  for (let i = 1; i < times.length; i++) gap = Math.min(gap, times[i] - times[i - 1]);
  return gap;
}
