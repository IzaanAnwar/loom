import { expect, test } from '@playwright/test';
import { writeFileSync } from 'node:fs';

// The 20-session room live (about 90 people, random traffic three times a second) for 10 seconds: frame times
// from requestAnimationFrame, and a Chrome trace of the same window for the GPU side.
const OUT = process.env.LOOM_OFFICE_SHOTS ?? 'test-results/office';
const FRAMES = 600;

test('perf: 20 roommates hold 60 fps', async ({ page, browser }) => {
  await page.goto('/harness.html?fixture=twenty&theme=light');
  await expect(page.locator('canvas.office-canvas')).toBeVisible();
  // the intro flight (2.4 s) and the first shader compiles are over before the window starts
  await page.waitForFunction(() => performance.now() > 4000 && !!(window as unknown as { __officeStats?: unknown }).__officeStats);
  await browser.startTracing(page, { path: `${OUT}/office-20.trace.json`, categories: ['devtools.timeline', 'disabled-by-default-devtools.timeline.frame', 'gpu'] });
  const frames = await page.evaluate(
    (n) =>
      new Promise<number[]>((resolve) => {
        const ts: number[] = [];
        const step = (t: number) => {
          ts.push(t);
          if (ts.length > n) resolve(ts);
          else requestAnimationFrame(step);
        };
        requestAnimationFrame(step);
      }),
    FRAMES,
  );
  await browser.stopTracing();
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
    office: stats,
  };
  writeFileSync(`${OUT}/office-20.perf.json`, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report));
  expect(report.fps).toBeGreaterThan(57);
  expect(report.p95_ms).toBeLessThan(20);
});
