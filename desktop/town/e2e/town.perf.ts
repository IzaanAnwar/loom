import { expect, test } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'node:fs';

// A 200-resident town for OFFICE_PERF_SECS seconds (10 by default) with the camera always moving: it orbits, and
// every 3 s it flies between the city and a district, so the frames cover every level of detail; meanwhile a
// resident changes status 3 times a second. Frame times, draw calls and triangles from requestAnimationFrame.
// Triangles are reported, not budgeted: the draw calls, GPU bytes and memory are (see `budget.perf.ts`).
const OUT = process.env.OFFICE_SHOTS ?? 'shots/town';
mkdirSync(OUT, { recursive: true });
const SECS = Number(process.env.OFFICE_PERF_SECS ?? 10);
const N = Number(process.env.TOWN_RESIDENTS ?? 200);

test(`perf: ${N} residents hold 60 fps under 250 draw calls`, async ({ page, browserName }) => {
  test.setTimeout((SECS + 60) * 1000);
  await page.goto(`/harness.html?town=big&n=${N}&theme=light`);
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  await page.waitForFunction(() => performance.now() > 3000);
  const r = await page.evaluate(
    (secs) =>
      new Promise<{ frames: number[]; calls: number[]; tris: number[]; full: number[] }>((resolve) => {
        const page = (window as any).townPage;
        const fake = (window as any).fakeTown;
        const s = page.stage;
        const ids = [...page.model.residents.keys()] as string[];
        const districts = [...page.model.districts.keys()] as string[];
        const statuses = ['busy', 'idle', 'waiting', 'resting'];
        const out = { frames: [] as number[], calls: [] as number[], tris: [] as number[], full: [] as number[] };
        let n = 0;
        const t0 = performance.now();
        const traffic = setInterval(() => fake.push([{ op: 'res~', id: ids[n++ % ids.length], f: { status: statuses[n % 4] } }]), 333);
        let leg = 0;
        const fly = setInterval(() => {
          leg++;
          s.go(leg % 2 ? { kind: 'district', id: districts[leg % districts.length] } : { kind: 'city' });
        }, 3000);
        let seen = s.drawn;
        const step = (t: number) => {
          // keep the camera orbiting so every frame is drawn
          s.controls.autoRotate = true;
          s.controls.autoRotateSpeed = 1.5;
          s.invalidate();
          out.frames.push(t);
          // the renderer's counters are the last drawn frame's: count each drawn frame once
          if (s.drawn !== seen) {
            seen = s.drawn;
            out.calls.push(s.calls);
            out.tris.push(s.triangles);
            out.full.push(s.fullCount);
          }
          if (t - t0 > secs * 1000) {
            clearInterval(traffic);
            clearInterval(fly);
            resolve(out);
          } else requestAnimationFrame(step);
        };
        requestAnimationFrame(step);
      }),
    SECS,
  );
  const sortN = (a: number[]) => [...a].sort((x, y) => x - y);
  const gaps = r.frames.slice(1).map((t, i) => t - r.frames[i]);
  const sorted = sortN(gaps);
  const pct = (p: number) => sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))];
  const secs = (r.frames[r.frames.length - 1] - r.frames[0]) / 1000;
  const calls = sortN(r.calls),
    tris = sortN(r.tris);
  const report = {
    residents: N,
    frames: gaps.length,
    secs: +secs.toFixed(2),
    fps: +(gaps.length / secs).toFixed(1),
    median_ms: +pct(0.5).toFixed(2),
    p95_ms: +pct(0.95).toFixed(2),
    p99_ms: +pct(0.99).toFixed(2),
    worst_ms: +sorted[sorted.length - 1].toFixed(2),
    over_20ms: gaps.filter((g) => g > 20).length,
    draw_calls_median: calls[Math.floor(calls.length / 2)],
    draw_calls_max: calls[calls.length - 1],
    triangles_median: tris[Math.floor(tris.length / 2)],
    triangles_max: tris[tris.length - 1],
    full_characters_max: Math.max(...r.full),
    browser: browserName,
  };
  writeFileSync(`${OUT}/town-${N}-${browserName}.perf.json`, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report));
  expect(report.draw_calls_max).toBeLessThan(250);
  expect(calls.length).toBeGreaterThan(gaps.length * 0.9);
  expect(report.full_characters_max).toBeLessThanOrEqual(24);
  expect(report.fps).toBeGreaterThan(55);
});
