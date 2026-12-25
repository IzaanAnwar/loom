import { expect, test } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'node:fs';

// The 20-session room live (about 90 people, random traffic three times a second) for OFFICE_PERF_SECS seconds
// (10 by default): frame times and draw calls from requestAnimationFrame, and in Chrome a trace of the same window
// for the GPU side.
const OUT = process.env.OFFICE_SHOTS ?? 'shots/office';
mkdirSync(OUT, { recursive: true });
const SECS = Number(process.env.OFFICE_PERF_SECS ?? 10);
const FRAMES = SECS * 60;

test('perf: 20 roommates hold 60 fps', async ({ page, browser, browserName }) => {
  test.setTimeout((SECS + 60) * 1000);
  const chrome = browserName === 'chromium';
  const name = chrome ? 'office-20' : `office-20-${browserName}`;
  await page.goto('/harness.html?page=office&fixture=twenty&theme=light');
  await expect(page.locator('canvas.office-canvas')).toBeVisible();
  // the intro flight (2.4 s) and the first shader compiles are over before the window starts
  await page.waitForFunction(() => performance.now() > 4000 && !!(window as unknown as { __officeStats?: unknown }).__officeStats);
  if (chrome) await browser.startTracing(page, { path: `${OUT}/${name}.trace.json`, categories: ['devtools.timeline', 'disabled-by-default-devtools.timeline.frame', 'gpu'] });
  const { frames, calls } = await page.evaluate(
    (n) =>
      new Promise<{ frames: number[]; calls: number[] }>((resolve) => {
        const stage = (window as any).officePage.scene3d.stageForTests;
        const frames: number[] = [],
          calls: number[] = [];
        const step = (t: number) => {
          frames.push(t);
          calls.push(stage.calls);
          if (frames.length > n) resolve({ frames, calls });
          else requestAnimationFrame(step);
        };
        requestAnimationFrame(step);
      }),
    FRAMES,
  );
  if (chrome) await browser.stopTracing();
  const drawn = [...calls].sort((a, b) => a - b);
  const gaps = frames.slice(1).map((t, i) => t - frames[i]);
  const sorted = [...gaps].sort((a, b) => a - b);
  const pct = (p: number) => sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))];
  const secs = (frames[frames.length - 1] - frames[0]) / 1000;
  const stats = await page.evaluate(() => (window as unknown as { __officeStats?: unknown }).__officeStats);
  const report = {
    frames: gaps.length,
    secs: +secs.toFixed(2),
    fps: +(gaps.length / secs).toFixed(1),
    median_ms: +pct(0.5).toFixed(2),
    p95_ms: +pct(0.95).toFixed(2),
    p99_ms: +pct(0.99).toFixed(2),
    worst_ms: +sorted[sorted.length - 1].toFixed(2),
    over_20ms: gaps.filter((g) => g > 20).length,
    draw_calls_median: drawn[Math.floor(drawn.length / 2)],
    draw_calls_max: drawn[drawn.length - 1],
    browser: browserName,
    office: stats,
  };
  writeFileSync(`${OUT}/${name}.perf.json`, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report));
  expect(report.fps).toBeGreaterThan(57);
  expect(report.p95_ms).toBeLessThan(20);
  expect(report.draw_calls_max).toBeLessThan(300);
});
