import { expect, test } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'node:fs';

// A slower Mac, roughly: Chrome slows its main thread 4x (about an M1 against this M4's CPU) and the town runs on
// Low, the tier Auto picks when frames are slow. The GPU is not slowed (nothing can be, from here), so this
// measures the CPU side only: each drawn frame's main-thread time while the camera flies and residents change, and
// what a count change costs. Reported, with a check that a flight still holds 30 fps.
const OUT = process.env.OFFICE_SHOTS ?? 'shots/town';
mkdirSync(OUT, { recursive: true });
const THROTTLE = 4;
const MOVE_SECS = 10;

test('a slower Mac: 4x slower CPU, the Low tier, 200 residents', async ({ page, browserName }) => {
  test.skip(browserName !== 'chromium', 'CPU throttling is a Chrome inspector feature');
  test.setTimeout(150_000);
  await page.goto('/harness.html?town=big&n=200&theme=light&hour=10.5&tier=low');
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => page.evaluate(() => (window as any).townPage.stage.mode), { timeout: 20_000 }).toBe('rest');
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: THROTTLE });
  // every drawn frame's main-thread time and when it was drawn
  await page.evaluate(() => {
    const w = window as any;
    const s = w.townPage.stage;
    w.slow = { ms: [] as number[], at: [] as number[] };
    const tick = s.tick.bind(s);
    s.tick = (now: number) => {
      const t0 = performance.now();
      const drew = tick(now);
      if (drew) w.slow.ms.push(performance.now() - t0), w.slow.at.push(t0);
      return drew;
    };
    const statuses = ['busy', 'idle', 'waiting', 'resting'];
    let n = 0;
    w.traffic = setInterval(() => w.fakeTown.push([{ op: 'res~', id: `s-${n++ % 32}`, f: { status: statuses[n % 4] } }]), 333);
  });
  const box = (await page.locator('canvas.town-canvas').boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  for (let t = 0; t < MOVE_SECS; t += 2) {
    await page.keyboard.press(String(1 + ((t / 2) % 3)));
    for (let k = 0; k < 8; k++) await page.mouse.wheel(0, k < 4 ? -120 : 120);
    await page.waitForTimeout(1500);
  }
  const got = await page.evaluate(() => {
    const w = window as any;
    clearInterval(w.traffic);
    return w.slow as { ms: number[]; at: number[] };
  });
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: 1 });
  const sorted = [...got.ms].sort((a, b) => a - b);
  const gaps = got.at.slice(1).map((t, i) => t - got.at[i]).filter((g) => g < 100).sort((a, b) => a - b);
  const q = (a: number[], p: number) => +a[Math.min(a.length - 1, Math.floor(a.length * p))].toFixed(1);
  const report = {
    browser: browserName,
    stand_in: `CPU slowed ${THROTTLE}x (about an M1), Low tier, GPU not slowed`,
    frames: got.ms.length,
    frame_cpu_median_ms: q(sorted, 0.5),
    frame_cpu_p95_ms: q(sorted, 0.95),
    frame_cpu_max_ms: q(sorted, 1 - 1e-9),
    moving_gap_median_ms: gaps.length ? q(gaps, 0.5) : null,
    moving_gap_p95_ms: gaps.length ? q(gaps, 0.95) : null,
  };
  writeFileSync(`${OUT}/slow-mac-${browserName}.json`, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report));
  // a flight still holds 30 fps on the slower CPU
  expect(report.moving_gap_median_ms!).toBeLessThan(34);
});
