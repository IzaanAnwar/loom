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
    // the chip names the rain the sky draws
    await expect(page.locator('.top-bar .wx')).toHaveText("Rain over Weft: GitHub won't start CI · disk 41 GB");
    await expect(page.locator('.district', { hasText: 'Loom' })).toContainText('31 shipped · 5 in review · +4 today');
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
    // tags up close: as many as stand near, never past the cap
    const tags = await page.locator('.town-labels .tag').count();
    expect(tags).toBeGreaterThan(20);
    expect(tags).toBeLessThanOrEqual(40);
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
      // a helper's conversation is its session's
      await page.locator('.panel.open').getByRole('button', { name: 'Open conversation' }).click();
      expect(await page.evaluate(() => (window as any).opened)).toBe('s-haru');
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

test('the owner writes to a resident, runs the hall and the yard, and reads a plaque, all through loom', async ({ page }) => {
  const errors = await open(page, 'town=small&theme=light');
  const card = page.locator('.panel.open');
  const fake = (k: 'calls' | 'args') => page.evaluate((key) => (window as any).fakeTown[key], k);
  // a letter: how it travels first, then the receipt
  await page.evaluate(() => (window as any).townPage.select({ kind: 'resident', id: 's-haru/bram' }, true));
  await card.getByRole('button', { name: 'Talk to Bram' }).click();
  await expect(card).toContainText('at its next tool call');
  await card.getByRole('textbox', { name: 'Letter to Bram' }).fill('check the threshold too');
  // a delta while typing keeps the draft and the caret
  await page.evaluate(() => (window as any).fakeTown.push([{ op: 'res~', id: 's-haru/bram', f: { action: 'reading the rule' } }]));
  await expect(card).toContainText('reading the rule');
  await expect(card.getByRole('textbox', { name: 'Letter to Bram' })).toHaveValue('check the threshold too');
  await expect(card.getByRole('textbox', { name: 'Letter to Bram' })).toBeFocused();
  await card.getByRole('button', { name: 'Send' }).click();
  await expect(card).toContainText('Waiting to go');
  expect((await fake('args'))['town.say']).toEqual({ to: 's-haru/bram', text: 'check the threshold too' });
  expect((await fake('calls'))['town.receipts']).toBe(1);
  await page.screenshot({ path: `${OUT}/letter-light.png` });
  // the hall: laws read when it opens; revoke one, make a revoked one again
  await page.evaluate(() => (window as any).townPage.select({ kind: 'place', id: 'hall' }, true));
  await expect(card).toContainText('L-1');
  await expect(card).toContainText('1 standing law');
  // no word of the town shows through the card or the bars
  const through = () => page.evaluate(() => {
    const glass = [...document.querySelectorAll('.town .glass')].filter((g) => (g as HTMLElement).offsetParent).map((g) => g.getBoundingClientRect()).filter((r) => r.width && r.height);
    const words = [...document.querySelectorAll('.town .tag, .town .lm, .town .district, .town .chip')].filter((e) => !e.classList.contains('gone') && (e as HTMLElement).offsetParent && getComputedStyle(e).visibility !== 'hidden');
    return words.filter((e) => {
      const r = e.getBoundingClientRect();
      return glass.some((g) => r.left < g.right && r.right > g.left && r.top < g.bottom && r.bottom > g.top);
    }).map((e) => e.textContent);
  });
  await expect.poll(through, { timeout: 5000 }).toEqual([]);
  // both acts on a law look alike
  const looks = await card.locator('.btn.law-act').evaluateAll((bs) => bs.map((b) => getComputedStyle(b).backgroundColor));
  expect(new Set(looks).size).toBe(1);
  await page.screenshot({ path: `${OUT}/hall-light.png` });
  await card.getByRole('button', { name: 'Revoke' }).click();
  await expect.poll(() => fake('args').then((a) => a['town.law.revoke'])).toEqual({ law: 'L-1' });
  await card.getByRole('button', { name: 'Make again' }).first().click();
  await expect.poll(() => fake('args').then((a) => a['town.law.make'])).toBeTruthy();
  // the yard's plots
  await page.evaluate(() => (window as any).townPage.select({ kind: 'place', id: 'yard' }, true));
  await expect(card).toContainText('yard/juno/sky-shader-lut');
  await page.screenshot({ path: `${OUT}/yard-light.png` });
  // a plaque's record
  await page.evaluate(() => (window as any).townPage.select({ kind: 'place', id: 'memory' }, true));
  await card.getByRole('button', { name: /Ash/ }).click();
  await expect(card).toContainText('2 PRs merged');
  await expect(card.locator('.law', { hasText: 'github.com' })).toHaveCount(2);
  expect((await fake('args'))['town.plaque']).toEqual({ resident: 'p-ash' });
  await page.screenshot({ path: `${OUT}/plaque-light.png` });
  // the door lists Needs you's rows, as many as it counts: a plain ask answers here, the rest open in the app
  await page.evaluate(() => (window as any).townPage.select({ kind: 'place', id: 'door' }, true));
  await expect(card.locator('.law.need')).toHaveCount(10);
  expect((await fake('calls'))['needs_you.get']).toBe(1);
  await page.screenshot({ path: `${OUT}/door-light.png` });
  const d12 = card.locator('.law.need', { hasText: 'weftco/weft-cli' });
  const gate = card.locator('.law.need', { hasText: 'Release BEA-939' });
  await expect(gate.getByRole('button', { name: 'Approve' })).toHaveCount(0);
  await gate.getByRole('button', { name: 'Open' }).click();
  await expect.poll(() => fake('args').then((a) => a['town.clear'])).toEqual({ op: 'decision.card', args: { id: 'D-14' } });
  await card.locator('.law.need', { hasText: 'load-test notice' }).getByRole('button', { name: 'Open' }).click();
  await expect.poll(() => fake('args').then((a) => a['town.clear'])).toEqual({ op: 'needs_you.get', args: {} });
  // a plan is approved with its items on Today, never with a bare Approve here
  const plan = card.locator('.law.need', { hasText: 'Plan for BEA-996' });
  await expect(plan.getByRole('button', { name: 'Approve' })).toHaveCount(0);
  await plan.getByRole('button', { name: 'Open' }).click();
  await expect.poll(() => fake('args').then((a) => a['town.clear'])).toEqual({ op: 'decision.card', args: { id: 'D-17' } });
  await d12.getByRole('button', { name: 'Yes' }).click();
  await expect.poll(() => fake('args').then((a) => a['town.answer'])).toEqual({ id: 'D-12', answer: 'yes' });
  await expect(page.locator('.top-bar .needpill')).toHaveText('9 need you');
  await expect(card.locator('.law.need')).toHaveCount(9);
  // an ask's roadblock offers its law; the answer opens in the app
  await page.evaluate(() => (window as any).townPage.select({ kind: 'block', id: 'ask:D-12' }, true));
  await card.getByRole('button', { name: 'Make it a law' }).click();
  await expect.poll(() => fake('args').then((a) => a['town.law.make'])).toEqual({ kind: 'config:gh.repos@weftco', from: ['D-12'] });
  await card.getByRole('button', { name: 'Answer D-12' }).click();
  await expect.poll(() => fake('args').then((a) => a['town.clear'])).toEqual({ op: 'decision.card', args: { id: 'D-12' } });
  await page.screenshot({ path: `${OUT}/ask-law-light.png` });
  expect(errors).toEqual([]);
});

test('a resident says something: a bubble over its head for a few seconds, and no frame drawn for it', async ({ page }) => {
  const errors = await open(page, 'town=small&theme=light');
  // Haru at its desk, a hand up for the owner; Bram works in the same home, so nobody walks
  await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'home', id: 's-haru' }, true));
  await settle(page);
  await page.waitForTimeout(1500);
  const drawn = () => page.evaluate(() => (window as any).townPage.stage.drawn as number);
  const before = await drawn();
  await page.evaluate(() => (window as any).fakeTown.push([{ op: 'cue', c: { k: 'talk', from: 's-haru', to: 's-haru/bram', id: 'M-9', kind: 'ask', text: 'Check the threshold before you merge' } }]));
  const bubble = page.locator('.tag .say-bubble', { hasText: 'Check the threshold' });
  await expect(bubble).toBeVisible();
  const box = (await bubble.boundingBox())!;
  expect(box.x >= 0 && box.y >= 0 && box.x + box.width <= 1440 && box.y + box.height <= 900, 'the bubble is on screen').toBe(true);
  // past its 0.18 s fade-in
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/bubble-light.png` });
  expect(await drawn(), 'a bubble is page text: the scene is not drawn again for it').toBe(before);
  await expect(bubble).toHaveCount(0, { timeout: 7000 });
  expect(errors).toEqual([]);
});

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

test('a change updates its row in the list in place: open branches stay open and focus stays put', async ({ page }) => {
  await open(page, 'town=small&theme=light&nogl=1');
  const kai = page.locator('[data-key="resident:s-kai"]');
  await kai.focus();
  await page.keyboard.press('ArrowRight');
  await expect(kai).toHaveAttribute('aria-expanded', 'true');
  await page.evaluate(() => ((window as any).kaiRow = document.querySelector('[data-key="resident:s-kai"]')));
  await page.evaluate(() => (window as any).fakeTown.push([{ op: 'res~', id: 's-kai', f: { status: 'idle', action: 'reading the diff' } }]));
  await expect(kai).toHaveAttribute('aria-label', /^Kai, Claude, idle, reading the diff/);
  expect(await page.evaluate(() => (window as any).kaiRow === document.querySelector('[data-key="resident:s-kai"]'))).toBe(true);
  await expect(kai).toHaveAttribute('aria-expanded', 'true');
  await expect(kai).toBeFocused();
});

test("20 visits inside a home and back share the town's one WebGL context, and none is lost", async ({ page }) => {
  test.setTimeout(120_000);
  // every WebGL context the page makes, and every loss
  await page.addInitScript(() => {
    const w = window as any;
    w.glMade = 0;
    w.glLost = 0;
    const get = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, kind: string, ...rest: unknown[]) {
      const had = (this as any).__gl;
      const ctx = (get as any).call(this, kind, ...rest);
      if (/webgl/.test(kind) && ctx && !had) ((this as any).__gl = true), w.glMade++, this.addEventListener('webglcontextlost', () => w.glLost++);
      return ctx;
    } as typeof get;
  });
  await open(page, 'town=small&theme=light');
  await settle(page);
  await page.evaluate(() => (window as any).townPage.select({ kind: 'resident', id: 's-haru' }, false));
  for (let i = 0; i < 20; i++) {
    await page.getByRole('button', { name: 'Inside' }).click();
    await expect(page.locator('.inside [data-ready="true"]')).toBeAttached({ timeout: 30_000 });
    await expect(page.locator('.inside canvas')).toHaveCount(1);
    await page.getByRole('button', { name: '‹ Town' }).click();
    await expect(page.locator('.inside')).toBeHidden();
    await expect(page.locator('.town-host canvas.town-canvas, canvas.town-canvas')).toHaveCount(1);
  }
  expect(await page.evaluate(() => [(window as any).glMade, (window as any).glLost])).toEqual([1, 0]);
  // and the town draws again on its own canvas
  const drawn = await page.evaluate(() => (window as any).townPage.stage.drawn as number);
  await page.evaluate(() => (window as any).townPage.stage.invalidate());
  await expect.poll(() => page.evaluate(() => (window as any).townPage.stage.drawn as number)).toBeGreaterThan(drawn);
  expect(await colours(page)).toBeGreaterThan(40);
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
  await expect(page.locator('.sr[aria-live]')).toContainText('Moving Kai’s home in Beacon: lot 1 of 2');
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('.sr[aria-live]')).toContainText('Lot 2 of 2, swaps with Shiro');
  await page.keyboard.press('Enter');
  // loom gets its own lot, Shiro's, and swaps the two; the street then draws Shiro first
  await expect.poll(() => page.evaluate(() => !!(window as any).fakeTown.args['town.pin'])).toBe(true);
  expect(await page.evaluate(() => (window as any).fakeTown.args['town.pin'])).toEqual({ resident: 's-kai', district: 'beacon', x: 31, z: -14 });
  await expect.poll(() => page.evaluate(() => {
    const m = (window as any).townPage.model;
    return [m.homesIn('beacon').map((r: any) => r.id), m.residents.get('s-kai').lot.pinned];
  })).toEqual([['s-shiro', 's-kai'], true]);
});

test('a loom without the town feed shows the list with the news, never an error', async ({ page }) => {
  await page.goto('/harness.html?town=small&theme=light&old=1');
  await expect(page.locator('.town-tree [role=status]')).toHaveText('The town arrives with the next loom update.');
  await expect(page.locator('.town')).toHaveClass(/listing/);
  await expect(page.locator('.error-slot')).toBeEmpty();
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
  // shown again: one read to catch up, then nothing until loom changes
  await hide(true);
  await hide(false);
  const shown = await state();
  await page.waitForTimeout(1000);
  expect((await state()).next - shown.next).toBeLessThanOrEqual(1);
});

test('hidden past the release, the town lets go of its context and keeps its model; shown, it opens where it was', async ({ page }) => {
  const errors = await open(page, 'town=small&theme=light&release=300');
  await settle(page);
  await page.evaluate(() => (window as any).townPage.select({ kind: 'resident', id: 's-haru' }, false));
  await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'district', id: 'loom' }, true));
  await settle(page);
  const kept = await page.evaluate(() => (window as any).townPage.stage.keep());
  const hide = (hidden: boolean) =>
    page.evaluate((hidden) => {
      Object.defineProperty(document, 'visibilityState', { value: hidden ? 'hidden' : 'visible', configurable: true });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
  // hidden briefly: nothing is let go, the same stage draws on
  await page.evaluate(() => ((window as any).townPage.stage.kept = true));
  await hide(true);
  await hide(false);
  await page.waitForTimeout(500);
  expect(await page.evaluate(() => (window as any).townPage.stage?.kept)).toBe(true);
  await hide(true);
  await expect.poll(() => page.evaluate(() => !!(window as any).townPage.stage)).toBe(false);
  await expect(page.locator('canvas.town-canvas')).toHaveCount(0);
  // a change while released lands in the model once shown
  await page.evaluate(() => (window as any).fakeTown.push([{ op: 'sum', s: { need_you: 9 } }]));
  await hide(false);
  await expect(page.locator('canvas.town-canvas')).toHaveCount(1);
  await expect.poll(() => page.evaluate(() => (window as any).townPage.stage.drawn)).toBeGreaterThan(0);
  const back = await page.evaluate(() => (window as any).townPage.stage.keep());
  expect(back.view).toEqual(kept.view);
  expect(back.at.map(Math.round)).toEqual(kept.at.map(Math.round));
  expect(back.tier).toBe(kept.tier);
  await expect(page.locator('.top-bar .needpill')).toHaveText('9 need you');
  // the model was kept: no second snapshot
  expect(await page.evaluate(() => (window as any).fakeTown.calls['town.snapshot'])).toBe(1);
  await expect(page.locator('.panel.open')).toContainText('Haru');
  expect(errors).toEqual([]);
});

test("released while inside a home, the town opens on that home's inside again", async ({ page }) => {
  const errors = await open(page, 'town=small&theme=light&release=300');
  await settle(page);
  await page.evaluate(() => (window as any).townPage.select({ kind: 'resident', id: 's-haru' }, false));
  await page.getByRole('button', { name: 'Inside' }).click();
  await expect(page.locator('.inside [data-ready="true"]')).toBeAttached({ timeout: 30_000 });
  const hide = (hidden: boolean) =>
    page.evaluate((hidden) => {
      Object.defineProperty(document, 'visibilityState', { value: hidden ? 'hidden' : 'visible', configurable: true });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
  await hide(true);
  await expect.poll(() => page.evaluate(() => !!(window as any).townPage.stage)).toBe(false);
  await expect(page.locator('canvas')).toHaveCount(0);
  await hide(false);
  await expect(page.locator('.inside [data-ready="true"]')).toBeAttached({ timeout: 30_000 });
  await expect(page.locator('canvas')).toHaveCount(1);
  await page.getByRole('button', { name: '‹ Town' }).click();
  await expect(page.locator('.inside')).toBeHidden();
  await expect(page.locator('canvas.town-canvas')).toHaveCount(1);
  expect(errors).toEqual([]);
});

test('a town that stopped after crashes is the list, with a Reopen', async ({ page }) => {
  await page.goto('/harness.html?town=small&theme=light&stopped=1');
  await expect(page.locator('.town')).toHaveClass(/listing/);
  await expect(page.locator('.town canvas')).toHaveCount(0);
  await expect(page.locator('.stopped')).toContainText('The town stopped.');
  await page.getByRole('button', { name: 'Reopen' }).click();
  expect(await page.evaluate(() => (window as any).reopened)).toBe(1);
});

test('the town reads loom only when woken, at most twice a second', async ({ page }) => {
  await open(page, 'town=small&theme=light');
  await settle(page);
  const reads = () => page.evaluate(() => ((window as any).fakeTown.calls['town.next'] ?? 0) as number);
  const a = await reads();
  // the core answers at once; at rest nothing wakes the page, so it asks nothing
  await page.waitForTimeout(3000);
  expect(await reads()).toBe(a);
  // a burst of 20 changes in a second is a few reads, and the last change shows
  await page.evaluate(
    () =>
      new Promise<void>((done) => {
        let n = 0;
        const t = setInterval(() => {
          (window as any).fakeTown.push([{ op: 'sum', s: { need_you: 20 + ++n } }]);
          if (n === 20) clearInterval(t), done();
        }, 50);
      }),
  );
  await expect(page.locator('.top-bar .needpill')).toHaveText('40 need you');
  expect(await reads() - a).toBeLessThanOrEqual(4);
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
