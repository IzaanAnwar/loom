import { expect, test, type Page } from '@playwright/test';

// The town on the test page: each view (city, district, home, inside) of the designer's town and of a 200-resident
// town, light and dark, saved for review; then what must hold on any GPU: the scene is drawn, words come from loom's
// numbers, no network, the list without WebGL, an old loom, hiding, dragging a home.
const OUT = process.env.OFFICE_SHOTS ?? 'shots/town';

async function open(page: Page, query: string) {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  await page.goto(`/harness.html?${query}`);
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  return errors;
}

/** Lets the camera settle and draws a frame. */
async function settle(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((done) => {
        let n = 0;
        const step = () => (++n > 40 ? done() : requestAnimationFrame(step));
        requestAnimationFrame(step);
      }),
  );
}

/** The canvas is drawn: many distinct colours, not one clear colour. */
async function colours(page: Page): Promise<number> {
  return page.evaluate(() => {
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
}

const stats = (page: Page) => page.evaluate(() => {
  const s = (window as any).townPage.stage;
  // a fresh frame, so the counters are this view's and not an earlier frame's
  s.render();
  // where the triangles go, by material, for the report
  const by: Record<string, number> = {};
  s.scene.traverseVisible((o: any) => {
    if (!o.isMesh) return;
    const g = o.geometry;
    const tris = ((g.index ? g.index.count : g.attributes.position.count) / 3) * (o.isInstancedMesh ? o.count : 1);
    const name = (o.material?.name || o.material?.type || '?') + (o.isInstancedMesh ? ' (instanced)' : o.isSkinnedMesh ? ' (rig)' : '');
    by[name] = (by[name] ?? 0) + Math.round(tris);
  });
  const top = Object.entries(by).sort((a, b) => b[1] - a[1]).slice(0, 6);
  return { calls: s.calls as number, triangles: s.triangles as number, full: s.fullCount as number, top };
});

for (const theme of ['light', 'dark']) {
  test(`the designer's town, every view, ${theme}`, async ({ page }) => {
    const errors = await open(page, `town=small&theme=${theme}`);
    await settle(page);
    expect(await colours(page)).toBeGreaterThan(60);
    // the top bar shows loom's numbers as sent
    await expect(page.locator('.top-bar')).toContainText('6 homes · 12 helpers');
    await expect(page.locator('.top-bar .needpill')).toHaveText('10 need you');
    await expect(page.locator('.lm', { hasText: 'Your door' })).toContainText('10 need you');
    await expect(page.locator('.district', { hasText: 'Loom' })).toContainText('31 shipped · 5 in review · +4 overnight');
    await page.screenshot({ path: `${OUT}/town-city-${theme}.png` });
    await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'district', id: 'loom' }, true));
    await settle(page);
    await expect(page.locator('.tag', { hasText: 'Haru' })).toBeVisible();
    await page.screenshot({ path: `${OUT}/town-district-${theme}.png` });
    await page.evaluate(() => (window as any).townPage.select({ kind: 'resident', id: 's-haru' }, false));
    await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'home', id: 's-haru' }, true));
    await settle(page);
    const home = await stats(page);
    expect(home.full).toBeGreaterThan(0);
    await expect(page.locator('.panel.open')).toContainText('Talk to Haru');
    await page.screenshot({ path: `${OUT}/town-home-${theme}.png` });
    await page.getByRole('button', { name: 'Inside' }).click();
    await expect(page.locator('.inside [data-ready="true"]')).toBeAttached({ timeout: 30_000 });
    await settle(page);
    await page.screenshot({ path: `${OUT}/town-inside-${theme}.png` });
    await page.getByRole('button', { name: '‹ Town' }).click();
    await expect(page.locator('.inside')).toBeHidden();
    expect(errors).toEqual([]);
  });

  test(`a 200-resident town, ${theme}`, async ({ page }) => {
    const errors = await open(page, `town=big&n=200&theme=${theme}`);
    await settle(page);
    const city = await stats(page);
    expect(city.full).toBe(0);
    expect(city.calls).toBeLessThan(300);
    await page.screenshot({ path: `${OUT}/town-200-city-${theme}.png` });
    const first = await page.evaluate(() => [...(window as any).townPage.model.districts.keys()][0] as string);
    await page.evaluate((id) => (window as any).townPage.stage.go({ kind: 'district', id }, true), first);
    await settle(page);
    const street = await stats(page);
    expect(street.full).toBeLessThanOrEqual(24);
    expect(street.calls).toBeLessThan(300);
    await page.screenshot({ path: `${OUT}/town-200-district-${theme}.png` });
    // up close every helper may be tagged: at most 40 tags at once, the most important first
    const home = await page.evaluate((d) => (window as any).townPage.model.homesIn(d)[0].id as string, first);
    await page.evaluate((id) => (window as any).townPage.stage.go({ kind: 'home', id }, true), home);
    await settle(page);
    expect(await page.locator('.town-labels .tag').count()).toBe(40);
    const close = await stats(page);
    expect(close.full).toBeLessThanOrEqual(24);
    expect(close.calls).toBeLessThan(300);
    await page.screenshot({ path: `${OUT}/town-200-home-${theme}.png` });
    console.log(JSON.stringify({ theme, city, street, close }));
    expect(errors).toEqual([]);
  });
}

// both looks, day and night: the city, a street, a home's card, talking to a helper, memory lane
for (const look of ['blocks', 'smooth'] as const)
  for (const theme of ['light', 'dark']) {
    test(`the ${look} look, ${theme}`, async ({ page }) => {
      const errors = await open(page, `town=small&theme=${theme}&look=${look}`);
      expect(await page.evaluate(() => (window as any).townPage.stage.lookName)).toBe(look);
      // every shader was compiled at load, the hidden ones too, so no later frame waits on one
      await page.evaluate(() => (window as any).townPage.stage.compiled);
      await settle(page);
      expect(await colours(page)).toBeGreaterThan(60);
      const shot = (name: string) => page.screenshot({ path: `${OUT}/look-${look}-${name}-${theme}.png` });
      await shot('city');
      await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'district', id: 'loom' }, true));
      await settle(page);
      await expect(page.locator('.tag', { hasText: 'Haru' })).toBeVisible();
      await shot('street');
      await page.evaluate(() => (window as any).townPage.select({ kind: 'resident', id: 's-haru' }, true));
      await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'home', id: 's-haru' }, true));
      await settle(page);
      expect((await stats(page)).full).toBeGreaterThan(0);
      await expect(page.locator('.panel.open')).toContainText('Talk to Haru');
      await shot('card');
      await page.evaluate(() => (window as any).townPage.select({ kind: 'resident', id: 's-haru/bram' }, false));
      await settle(page);
      await page.locator('.panel.open').getByRole('button', { name: /Talk to Bram/ }).click();
      expect(await page.evaluate(() => (window as any).opened)).toBe('s-haru/bram');
      await shot('helper');
      await page.keyboard.press('Escape');
      await page.evaluate(() => (window as any).townPage.select({ kind: 'place', id: 'memory' }, true));
      await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'place', id: 'memory' }, true));
      await settle(page);
      await expect(page.locator('.lm', { hasText: 'Memory lane' })).toBeVisible();
      await shot('memory');
      const s = await stats(page);
      console.log(JSON.stringify({ look, theme, memory: s }));
      expect(s.calls).toBeLessThan(250);
      expect(errors).toEqual([]);
    });
  }

test('⌘K switches the look and remembers it', async ({ page }) => {
  await open(page, 'town=small&theme=light');
  expect(await page.evaluate(() => (window as any).townPage.stage.lookName)).toBe('blocks');
  await page.keyboard.press('Meta+k');
  await page.keyboard.type('look');
  await expect(page.getByRole('option', { name: /Look: Blocks \/ Smooth/ })).toBeVisible();
  await page.keyboard.press('Enter');
  await expect.poll(() => page.evaluate(() => (window as any).townPage.stage.lookName)).toBe('smooth');
  await settle(page);
  expect(await colours(page)).toBeGreaterThan(60);
  await page.reload();
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  expect(await page.evaluate(() => (window as any).townPage.stage.lookName)).toBe('smooth');
});

test('the page reaches no network: fetches are refused by its policy', async ({ page }) => {
  await open(page, 'town=small&theme=light');
  const tries = await page.evaluate(async () => {
    const reach = (url: string) => fetch(url).then(() => 'reached', () => 'refused');
    return [await reach('/harness.html'), await reach('https://example.com/')];
  });
  expect(tries).toEqual(['refused', 'refused']);
});

test('without WebGL the town is a list, with the same data', async ({ page }) => {
  const errors = await open(page, 'town=small&theme=light&nogl=1');
  await expect(page.locator('canvas.town-canvas')).toHaveCount(0);
  const tree = page.getByRole('tree');
  // shown as the page, not only kept for VoiceOver
  await expect(page.locator('.town.listing')).toHaveCount(1);
  expect((await page.locator('.town-tree').boundingBox())!.width).toBeGreaterThan(300);
  await expect(tree.getByRole('treeitem', { name: /^Loom district, 31 shipped this month, 5 in review/ })).toBeVisible();
  await expect(tree.getByRole('treeitem', { name: /^Kai, Claude, busy, .*7 questions wait on you, 3 helpers/ })).toBeAttached();
  await page.screenshot({ path: `${OUT}/town-list-nogl.png` });
  // three.js reports the missing context itself; nothing else may fail
  expect(errors.filter((e) => !/Error creating WebGL context/.test(e))).toEqual([]);
});

test('the keyboard walks the tree and moves a home to another lot', async ({ page }) => {
  await open(page, 'town=small&theme=light');
  const tree = page.getByRole('tree');
  await tree.getByRole('treeitem').first().focus();
  // districts sort by name: Beacon first, with Kai and Shiro
  await page.keyboard.press('ArrowDown');
  await expect(page.locator(':focus')).toHaveAttribute('data-key', 'resident:s-kai');
  await page.keyboard.press('Enter');
  await expect(page.locator('.panel.open')).toContainText('Talk to Kai');
  await page.keyboard.press('m');
  await expect(page.locator('.sr[aria-live]')).toContainText('Moving Kai’s home in Beacon: lot 1 of 3');
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('.sr[aria-live]')).toContainText('Lot 2 of 3, swaps with Shiro');
  await page.keyboard.press('Enter');
  await expect.poll(() => page.evaluate(() => {
    const m = (window as any).townPage.model;
    return [m.residents.get('s-kai').lot.x, m.residents.get('s-kai').lot.pinned, m.residents.get('s-shiro').lot.x];
  })).toEqual([31, true, 20.5]);
});

test('a loom without the town feed says so instead of failing', async ({ page }) => {
  await page.goto('/harness.html?town=small&theme=light&old=1');
  await expect(page.getByRole('alert')).toHaveText("Town needs loom's town feed. Update loom to see the town.");
});

test('a hidden town stops drawing and reading, and catches up when shown', async ({ page }) => {
  await open(page, 'town=small&theme=light');
  await settle(page);
  const state = () => page.evaluate(() => ({ drawn: (window as any).townPage.stage.drawn as number, next: ((window as any).fakeTown.calls['town.next'] ?? 0) as number }));
  const hide = (hidden: boolean) =>
    page.evaluate((hidden) => {
      Object.defineProperty(document, 'visibilityState', { value: hidden ? 'hidden' : 'visible', configurable: true });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
  await hide(true);
  const before = await state();
  // a change while hidden is not read, and nothing is drawn
  await page.evaluate(() => (window as any).fakeTown.push([{ op: 'sum', s: { need_you: 11 } }]));
  await page.waitForTimeout(1500);
  expect(await state()).toEqual(before);
  await hide(false);
  await expect(page.locator('.top-bar .needpill')).toHaveText('11 need you');
  await expect.poll(async () => (await state()).drawn).toBeGreaterThan(before.drawn);
  // hidden and shown again while a read is parked: the old reader ends, so only one reads on
  await hide(true);
  await hide(false);
  const shown = await state();
  await page.waitForTimeout(1000);
  expect((await state()).next - shown.next).toBeLessThanOrEqual(1);
});

test('at rest the town draws nothing', async ({ page }) => {
  await open(page, 'town=small&theme=light');
  // the opening flight lands first
  await expect.poll(() => page.evaluate(() => (window as any).townPage.stage.mode), { timeout: 10_000 }).toBe('rest');
  const drawn = () => page.evaluate(() => (window as any).townPage.stage.drawn as number);
  const a = await drawn();
  await page.waitForTimeout(1500);
  expect(await drawn()).toBe(a);
});

test('residents come and go and the GPU memory returns to where it was', async ({ page }) => {
  test.setTimeout(120_000);
  await open(page, 'town=small&theme=light&view=home:s-haru');
  await settle(page);
  const memory = () => page.evaluate(async () => {
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const m = (window as any).townPage.stage.renderer.info.memory;
    return { geometries: m.geometries as number, textures: m.textures as number };
  });
  const base = await memory();
  for (let round = 0; round < 10; round++) {
    await page.evaluate((round) => {
      const page = (window as any).townPage;
      const add = Array.from({ length: 20 }, (_, i) => ({ op: 'res+', r: { id: `s-haru/x${round}-${i}`, kind: 'helper', name: `X${i}`, role: 'builder', parent: 's-haru', district: 'loom', seat: 8 + (i % 4), status: 'busy' } }));
      page.applyDelta({ cursor: page.model.cursor, ops: add });
      page.stage.tick(performance.now());
      page.applyDelta({ cursor: page.model.cursor, ops: add.map((a) => ({ op: 'res-', id: a.r.id })) });
      page.stage.tick(performance.now());
    }, round);
  }
  expect(await memory()).toEqual(base);
});
