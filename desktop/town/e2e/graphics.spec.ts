import { expect, test, type Page } from '@playwright/test';

// The block look's graphics, in each browser: the atlas holds every tile in its own cell (WebKit once got its
// neighbour's), the moon after dusk, a lost GPU context building the town again, the graphics tier in ⌘K, the
// hover and selection cues; then the app's own page (src/main.ts over a fake bridge) at day, golden hour, night and
// in a storm, saved for review.
const OUT = process.env.OFFICE_SHOTS ?? 'shots/town';

async function ready(page: Page, url: string) {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  await page.goto(url);
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  return errors;
}

/** Forty display frames: the camera lands and the town draws. */
const settle = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((done) => {
        let n = 0;
        const step = () => (++n > 40 ? done() : requestAnimationFrame(step));
        requestAnimationFrame(step);
      }),
  );

/** Distinct colours in the canvas (coarse): the scene is drawn, not one clear colour. */
const colours = (page: Page) =>
  page.evaluate(() => {
    const src = document.querySelector('canvas.town-canvas') as HTMLCanvasElement;
    const c = document.createElement('canvas');
    c.width = 160;
    c.height = 100;
    const g = c.getContext('2d')!;
    g.drawImage(src, 0, 0, c.width, c.height);
    const d = g.getImageData(0, 0, c.width, c.height).data;
    const seen = new Set<number>();
    for (let i = 0; i < d.length; i += 4) seen.add(((d[i] >> 4) << 8) | ((d[i + 1] >> 4) << 4) | (d[i + 2] >> 4));
    return seen.size;
  });

test('every atlas cell holds its own tile', async ({ page }) => {
  await ready(page, '/harness.html?town=small&theme=light&atlas=1');
  const at = await page.evaluate(() => {
    const c = document.getElementById('atlas') as HTMLCanvasElement;
    const tiles = (window as unknown as { atlasTile: Record<string, [number, number]> }).atlasTile;
    const g = c.getContext('2d')!;
    const cell = c.width / 8;
    const mean = (name: string) => {
      const [tx, ty] = tiles[name];
      const d = g.getImageData(tx * cell + cell / 4, (7 - ty) * cell + cell / 4, cell / 2, cell / 2).data;
      const m = [0, 0, 0];
      for (let i = 0; i < d.length; i += 4) for (let k = 0; k < 3; k++) m[k] += d[i + k] / (d.length / 4);
      return m.map(Math.round);
    };
    return { grass: mean('grass'), grassSide: mean('grassSide'), water: mean('water'), leaf: mean('leaf'), white: mean('white') };
  });
  // grass is green, the grass side brown, water blue, white white: none of them its neighbour
  expect(at.grass[1]).toBeGreaterThan(at.grass[0] + 20);
  expect(at.grassSide[0]).toBeGreaterThan(at.grassSide[2] + 20);
  expect(at.water[2]).toBeGreaterThan(at.water[0] + 40);
  expect(Math.min(...at.white)).toBeGreaterThan(200);
  expect(at.white).not.toEqual(at.leaf);
});

test('the top bar shows the moon after dusk, and the town is night', async ({ page }) => {
  // the small town has a CI cloud, which shows first, day or night: it clears here
  const clear = () => page.evaluate(() => (window as any).fakeTown.push([{ op: 'blk-', id: 'ci' }]));
  await ready(page, '/harness.html?town=small&theme=light&hour=21.5');
  await expect(page.locator('.top-bar .wx')).toHaveAttribute('data-sky', 'cloud');
  await clear();
  await expect(page.locator('.town.night')).toBeVisible();
  await expect(page.locator('.top-bar .wx')).toHaveAttribute('data-sky', 'moon');
  await ready(page, '/harness.html?town=small&theme=light&hour=12');
  await clear();
  await expect(page.locator('.town.night')).toHaveCount(0);
  await expect(page.locator('.top-bar .wx')).toHaveAttribute('data-sky', 'sun');
});

test('at rest no animation frame is even asked for', async ({ page }) => {
  await ready(page, '/harness.html?town=small&theme=light');
  await expect.poll(() => page.evaluate(() => (window as any).townPage.stage.mode), { timeout: 10_000 }).toBe('rest');
  const asked = await page.evaluate(async () => {
    let n = 0;
    const raf = window.requestAnimationFrame;
    window.requestAnimationFrame = (cb) => (n++, raf(cb));
    await new Promise((r) => setTimeout(r, 1500));
    window.requestAnimationFrame = raf;
    return n;
  });
  expect(asked).toBe(0);
});

test('on a 120 Hz display motion still draws at most 60 frames a second', async ({ page }) => {
  await ready(page, '/harness.html?town=small&theme=light');
  const gaps = await page.evaluate(() => {
    const s = (window as any).townPage.stage;
    s.go({ kind: 'district', id: 'loom' });
    // drive the loop by hand at 120 Hz: the draws it makes and when
    const t0 = performance.now() + 50;
    const at: number[] = [];
    for (let i = 1; i <= 120; i++) if (s.tick(t0 + (i * 1000) / 120)) at.push(t0 + (i * 1000) / 120);
    return at.slice(1).map((t, i) => t - at[i]);
  });
  expect(gaps.length).toBeGreaterThan(5);
  // the flight's last frame, when it settles, is a change and draws at once
  expect(Math.min(...gaps.slice(0, -1))).toBeGreaterThan(1000 / 60 - 2);
});

test('the minute tick draws nothing unless the light crosses into another phase', async ({ page }) => {
  await ready(page, '/harness.html?town=small&theme=light&hour=10.5');
  const rest = () => expect.poll(() => page.evaluate(() => (window as any).townPage.stage.mode), { timeout: 10_000 }).toBe('rest');
  await rest();
  // one tick, as the app sends each minute: the frames asked for and drawn in the next 1.5 s
  const tick = (hour: number) =>
    page.evaluate(async (hour) => {
      const stage = (window as any).townPage.stage;
      let asked = 0;
      const raf = window.requestAnimationFrame;
      window.requestAnimationFrame = (cb) => (asked++, raf(cb));
      const drawn = stage.drawn as number;
      (window as any).townPage.setClock(hour, { battery: false, lowPower: false });
      await new Promise((r) => setTimeout(r, 1500));
      window.requestAnimationFrame = raf;
      return { asked, drawn: (stage.drawn as number) - drawn };
    }, hour);
  expect(await tick(10.5 + 1 / 60)).toEqual({ asked: 0, drawn: 0 });
  expect(await tick(12)).toEqual({ asked: 0, drawn: 0 });
  // into golden hour: the light eases once
  expect((await tick(17.2)).drawn).toBeGreaterThan(2);
  await rest();
  expect(await tick(17.3)).toEqual({ asked: 0, drawn: 0 });
});

test('ages and resident-minutes follow the device clock on the minute tick, with no frame', async ({ page }) => {
  await ready(page, '/harness.html?town=small&theme=light&hour=10.5');
  // a selection flies the camera and outlines the pick: the tick is measured once that has settled
  const rest = () => expect.poll(() => page.evaluate(() => (window as any).townPage.stage.mode), { timeout: 10_000 }).toBe('rest');
  const card = page.locator('.panel .card');
  const minutes = async (re: RegExp) => Number(re.exec((await card.textContent()) ?? '')?.[1]);
  // five minutes on, as the app's tick says: the card's text moves, and nothing is drawn or asked for
  const tick = (mins: number) =>
    page.evaluate(async (mins) => {
      const w = window as any;
      let asked = 0;
      const raf = window.requestAnimationFrame;
      window.requestAnimationFrame = (cb) => (asked++, raf(cb));
      const drawn = w.townPage.stage.drawn as number;
      w.clockHour = 10.5 + mins / 60;
      w.townPage.setClock(w.clockHour, { battery: false, lowPower: false });
      await new Promise((r) => setTimeout(r, 1000));
      window.requestAnimationFrame = raf;
      return { asked, drawn: (w.townPage.stage.drawn as number) - drawn };
    }, mins);
  await page.evaluate(() => (window as any).townPage.select({ kind: 'resident', id: 's-haru' }, false));
  await rest();
  const age = /· (\d+) min ago/;
  await expect(card).toContainText(age);
  const before = await minutes(age);
  expect(await tick(5)).toEqual({ asked: 0, drawn: 0 });
  expect(await minutes(age)).toBe(before + 5);
  await page.evaluate(() => (window as any).townPage.select({ kind: 'block', id: 'ci' }, false));
  await rest();
  const lost = /(\d+) resident-minutes so far/;
  expect(await minutes(lost)).toBe(232 + 5);
  expect(await tick(15)).toEqual({ asked: 0, drawn: 0 });
  expect(await minutes(lost)).toBe(232 + 15);
});

test('a delta draws a frame only when it changes something drawn', async ({ page }) => {
  await ready(page, '/harness.html?town=small&theme=light&hour=10.5');
  const rest = () => expect.poll(() => page.evaluate(() => (window as any).townPage.stage.mode), { timeout: 10_000 }).toBe('rest');
  await rest();
  // one delta from loom, as the app wakes the page for it: frames asked for and drawn until it is applied and 1 s on
  const send = (ops: unknown[]) =>
    page.evaluate(async (ops) => {
      const w = window as any;
      const stage = w.townPage.stage;
      let asked = 0;
      const raf = window.requestAnimationFrame;
      window.requestAnimationFrame = (cb) => (asked++, raf(cb));
      const drawn = stage.drawn as number,
        version = w.townPage.model.version as number;
      w.fakeTown.push(ops);
      while (w.townPage.model.version === version) await new Promise((r) => setTimeout(r, 20));
      await new Promise((r) => setTimeout(r, 1000));
      window.requestAnimationFrame = raf;
      return { asked, drawn: (stage.drawn as number) - drawn };
    }, ops);
  // figures only the bars show: nothing is drawn
  expect(await send([{ op: 'sum', s: { homes: 9, helpers: 31, letters: 5 } }])).toEqual({ asked: 0, drawn: 0 });
  // the water tower drops to 12 GB, then a disk figure inside the same step of the tower draws nothing
  expect((await send([{ op: 'sum', s: { disk_free_gb: 12 } }])).drawn).toBeGreaterThan(0);
  await rest();
  expect(await send([{ op: 'sum', s: { disk_free_gb: 12.05 } }])).toEqual({ asked: 0, drawn: 0 });
  // a helper who stops typing changes its pane in the home's window, so the town draws
  expect((await send([{ op: 'res~', id: 's-kai/dara', f: { status: 'resting' } }])).drawn).toBeGreaterThan(0);
});

test('gentle life runs while the owner is here, then settles', async ({ page }) => {
  await ready(page, '/harness.html?town=small&theme=light&view=home:s-haru');
  await settle(page);
  const drawnOver = (ms: number) =>
    page.evaluate(async (ms) => {
      const s = (window as any).townPage.stage;
      const a = s.drawn as number;
      await new Promise((r) => setTimeout(r, ms));
      return (s.drawn as number) - a;
    }, ms);
  await page.evaluate(() => {
    const s = (window as any).townPage.stage;
    s.attendMs = 1500;
    window.dispatchEvent(new Event('focus'));
  });
  // residents type at their desks: about 30 frames a second, never 60
  const live = await drawnOver(1000);
  expect(live).toBeGreaterThan(10);
  expect(live).toBeLessThanOrEqual(32);
  await page.waitForTimeout(1000);
  expect(await drawnOver(1500)).toBe(0);
  expect(await page.evaluate(() => (window as any).townPage.stage.mode)).toBe('rest');
});

test('a lost GPU context builds the town again', async ({ page }) => {
  const errors = await ready(page, '/harness.html?town=small&theme=light');
  // freeing the old town's objects into the new context warns about each one
  page.on('console', (m) => /does not belong to this context/.test(m.text()) && errors.push(m.text()));
  await settle(page);
  const before = await page.evaluate(() => (window as any).townPage.stage.drawn as number);
  const shown = await colours(page);
  const steps = await page.evaluate(async () => {
    const gl = (window as any).townPage.stage.renderer.getContext() as WebGL2RenderingContext;
    const ext = gl.getExtension('WEBGL_lose_context')!;
    const event = (name: string) => new Promise<boolean>((r) => {
      gl.canvas.addEventListener(name, () => r(true), { once: true });
      setTimeout(() => r(false), 5000);
    });
    const lost = event('webglcontextlost');
    ext.loseContext();
    const wasLost = await lost;
    // the browser allows a restore only once the lost event is fully handled
    await new Promise((r) => setTimeout(r, 0));
    const back = event('webglcontextrestored');
    ext.restoreContext();
    return { lost: wasLost, restored: await back };
  });
  expect(steps).toEqual({ lost: true, restored: true });
  await settle(page);
  expect(await page.evaluate(() => (window as any).townPage.stage.drawn as number)).toBeGreaterThan(before);
  // the whole town is back, not just the sky: its static chunks are built again, not re-uploaded from nothing
  expect(await colours(page)).toBeGreaterThan(shown * 0.8);
  // three.js reports the loss itself; nothing else may fail
  expect(errors.filter((e) => !/context lost|CONTEXT_LOST/i.test(e))).toEqual([]);
});

test('⌘K picks a graphics tier and the app keeps it', async ({ page }) => {
  await ready(page, '/harness.html?town=small&theme=light&tier=balanced');
  expect(await page.evaluate(() => (window as any).townPage.stage.tierName)).toBe('balanced');
  await page.keyboard.press('Meta+k');
  await page.keyboard.type('graphics: low');
  await expect(page.getByRole('option', { name: /Graphics: Low/ })).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(page.locator('.town')).toHaveAttribute('data-tier', 'low');
  // the Low tier has no shadow map: buildings take their sun shadow from the light field
  expect(await page.evaluate(() => (window as any).townPage.stage.renderer.shadowMap.enabled)).toBe(false);
  await settle(page);
  expect(await colours(page)).toBeGreaterThan(60);
  await page.goto('/harness.html?town=small&theme=light');
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  await expect(page.locator('.town')).toHaveAttribute('data-tier', 'low');
});

test('hovering and selecting a resident outline it in a draw or two', async ({ page, browserName }) => {
  const errors = await ready(page, '/harness.html?town=small&theme=light&view=home:s-haru');
  await settle(page);
  const calls = () => page.evaluate(() => {
    const s = (window as any).townPage.stage;
    s.render();
    return s.calls as number;
  });
  const plain = await calls();
  await page.evaluate(() => {
    const p = (window as any).townPage;
    p.select({ kind: 'resident', id: 's-haru' }, false);
    p.stage.go({ kind: 'home', id: 's-haru' }, true);
    p.stage.hoverOn('s-haru/bram');
  });
  await settle(page);
  const cued = await calls();
  // the stencil mask, the outline, the halo and the ring
  expect(cued - plain).toBeGreaterThanOrEqual(3);
  expect(cued - plain).toBeLessThanOrEqual(6);
  await page.screenshot({ path: `${OUT}/graphics-hover-select-${browserName}.png` });
  await page.evaluate(() => (window as any).townPage.stage.hoverOn(null));
  expect(errors).toEqual([]);
});

// the app's own page, as the Mac app loads it
const STATES = [
  { name: 'day', query: 'hour=10.5' },
  { name: 'golden', query: 'hour=18.6' },
  { name: 'night', query: 'hour=21.5' },
  { name: 'storm', query: 'hour=14', storm: true },
];
for (const s of STATES)
  test(`the app's page: ${s.name}`, async ({ page, browserName }) => {
    const errors = await ready(page, `/app.html?n=60&theme=light&tier=balanced&${s.query}`);
    if (s.storm)
      await page.evaluate(() =>
        (window as any).fakeTown.push([{ op: 'blk+', b: { id: 'disk', kind: 'disk', title: 'Disk 1.2 GB free: builds wait', stops: [], since: '13:40', severity: 'stops', blast: { residents: 0, stopped: 0, since: 0 }, clears: [] } }]),
      );
    if (s.storm) await expect(page.locator('.top-bar .wx')).toHaveAttribute('data-sky', 'storm');
    await page.waitForTimeout(2000);
    // the app's canvas keeps no copy of its frame to read back: the meter on its context says it drew
    const drawn = await page.evaluate(() => {
      const f = (window as any).gpuMeter.frames as { calls: number }[];
      return { frames: f.length, calls: f.length ? f[f.length - 1].calls : 0 };
    });
    expect(drawn.frames).toBeGreaterThan(0);
    expect(drawn.calls).toBeGreaterThan(20);
    const shot = (v: string) => page.screenshot({ path: `${OUT}/app-${s.name}-${v}-${browserName}.png` });
    await shot('city');
    if (s.name === 'day' || s.name === 'night') {
      await page.keyboard.press('2');
      await page.waitForTimeout(1800);
      await shot('street');
    }
    expect(errors).toEqual([]);
  });
