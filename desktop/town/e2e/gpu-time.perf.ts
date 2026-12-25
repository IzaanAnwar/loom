import { expect, test } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'node:fs';

// GPU time per frame for a 200-resident town, from WebGL timer queries around each drawn frame (shadow, bloom and
// all), in the city, a district and a street, by day on Balanced and at night on High. Chrome only: WebKit has no
// timer queries. Target: under 8 ms a frame (the median); the slowest 5% get a looser bound, since other work on the
// machine shows up in the tail.
const OUT = process.env.OFFICE_SHOTS ?? 'shots/town';
mkdirSync(OUT, { recursive: true });
const N = Number(process.env.TOWN_RESIDENTS ?? 200);
const FRAMES = 120;
const TARGET_MS = 8;
const TAIL_MS = 10;

const CASES = [
  { name: 'day-balanced', query: 'hour=10.5&tier=balanced' },
  { name: 'night-high', query: 'hour=21.5&tier=high' },
];

for (const run of CASES)
  test(`gpu time: ${N} residents, ${run.name}`, async ({ page, browserName }) => {
    test.skip(browserName !== 'chromium', 'WebKit has no WebGL timer queries');
    test.setTimeout(120_000);
    await page.goto(`/harness.html?town=big&n=${N}&theme=light&${run.query}`);
    await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => page.evaluate(() => (window as any).townPage.stage.mode), { timeout: 15_000 }).toBe('rest');
    const r = await page.evaluate(async (frames) => {
      const page = (window as any).townPage;
      const s = page.stage;
      const gl = s.renderer.getContext() as WebGL2RenderingContext;
      const ext = gl.getExtension('EXT_disjoint_timer_query_webgl2');
      if (!ext) return null;
      const info = gl.getExtension('WEBGL_debug_renderer_info');
      const gpu = info ? String(gl.getParameter(info.UNMASKED_RENDERER_WEBGL)) : 'unknown';
      const pending: WebGLQuery[] = [];
      const ms: number[] = [];
      const draw = s.render.bind(s);
      s.render = (declutter?: boolean) => {
        const q = gl.createQuery()!;
        gl.beginQuery(ext.TIME_ELAPSED_EXT, q);
        draw(declutter);
        gl.endQuery(ext.TIME_ELAPSED_EXT);
        pending.push(q);
      };
      const collect = () => {
        while (pending.length && gl.getQueryParameter(pending[0], gl.QUERY_RESULT_AVAILABLE)) {
          const q = pending.shift()!;
          if (!gl.getParameter(ext.GPU_DISJOINT_EXT)) ms.push(gl.getQueryParameter(q, gl.QUERY_RESULT) / 1e6);
          gl.deleteQuery(q);
        }
      };
      const frame = () => new Promise((r) => requestAnimationFrame(r));
      const district = [...page.model.districts.keys()][0] as string;
      const home = [...page.model.residents.values()].find((x: any) => x.kind === 'session' && x.lot)?.id as string;
      const views = { city: { kind: 'city' }, district: { kind: 'district', id: district }, street: { kind: 'home', id: home } };
      const out: Record<string, number[]> = {};
      for (const [name, view] of Object.entries(views)) {
        s.go(view, true);
        for (let i = 0; i < 10; i++) await frame();
        ms.length = 0;
        // every frame drawn in full, as when the camera moves
        for (let i = 0; i < frames; i++) {
          s.invalidate();
          await frame();
          collect();
        }
        for (let i = 0; i < 20 && pending.length; i++) {
          await frame();
          collect();
        }
        out[name] = [...ms];
      }
      s.render = draw;
      return { gpu, out };
    }, FRAMES);
    expect(r, 'EXT_disjoint_timer_query_webgl2 is missing').not.toBeNull();
    const stats = (a: number[]) => {
      const s = [...a].sort((x, y) => x - y);
      const at = (p: number) => +s[Math.min(s.length - 1, Math.floor(p * s.length))].toFixed(2);
      return { frames: s.length, median_ms: at(0.5), p95_ms: at(0.95), max_ms: +s[s.length - 1].toFixed(2) };
    };
    const views = Object.fromEntries(Object.entries(r!.out).map(([k, v]) => [k, stats(v)]));
    const report = { residents: N, case: run.name, browser: browserName, gpu: r!.gpu, target_ms: TARGET_MS, tail_ms: TAIL_MS, views };
    console.log(JSON.stringify(report));
    writeFileSync(`${OUT}/gpu-time-${N}-${run.name}-${browserName}.json`, JSON.stringify(report, null, 2));
    for (const [name, v] of Object.entries(views)) {
      expect(v.frames, `${name}: timed frames`).toBeGreaterThan(FRAMES / 2);
      expect(v.median_ms, `${name}: GPU ms per frame (median)`).toBeLessThan(TARGET_MS);
      expect(v.p95_ms, `${name}: GPU ms per frame (p95)`).toBeLessThan(TAIL_MS);
    }
  });
