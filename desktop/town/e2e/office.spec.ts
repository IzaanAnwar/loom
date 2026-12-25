import { expect, test, type Page } from '@playwright/test';

// Fixed rooms, one frozen frame each: the 6-session room and the 20-session room, light and dark. The frames are
// saved for review; the checks are what must hold on any GPU (pixel-exact baselines differ between GPUs).
const OUT = process.env.OFFICE_SHOTS ?? 'shots/office';

async function open(page: Page, fixture: string, theme: string, extra = '') {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  await page.goto(`/harness.html?page=office&fixture=${fixture}&theme=${theme}&at=8${extra}`);
  await expect(page.locator('.office[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  return errors;
}

/** Pairs of shown name tags whose boxes overlap, by their text. */
async function overlaps(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const tags = [...document.querySelectorAll<HTMLElement>('.office-labels .tag')]
      .map((e) => ({ name: e.querySelector('b')?.textContent ?? '', r: e.getBoundingClientRect() }))
      .filter((t) => t.r.width > 0 && Number(getComputedStyle(document.body).opacity) > 0);
    const hits: string[] = [];
    for (let i = 0; i < tags.length; i++)
      for (let j = i + 1; j < tags.length; j++) {
        const [a, b] = [tags[i].r, tags[j].r];
        if (a.left < b.right - 1 && a.right > b.left + 1 && a.top < b.bottom - 1 && a.bottom > b.top + 1) hits.push(`${tags[i].name}/${tags[j].name}`);
      }
    return hits;
  });
}

/** The canvas is drawn: many distinct colours, not one clear colour. */
async function colours(page: Page): Promise<number> {
  return page.evaluate(() => {
    const src = document.querySelector('canvas.office-canvas') as HTMLCanvasElement;
    const c = document.createElement('canvas');
    c.width = 160;
    c.height = 100;
    const g = c.getContext('2d')!;
    g.drawImage(src, 0, 0, c.width, c.height);
    const px = g.getImageData(0, 0, c.width, c.height).data;
    const seen = new Set<number>();
    for (let i = 0; i < px.length; i += 4) seen.add((px[i] >> 4) * 256 + (px[i + 1] >> 4) * 16 + (px[i + 2] >> 4));
    return seen.size;
  });
}

for (const [fixture, mates] of [
  ['six', 6],
  ['twenty', 20],
] as const) {
  for (const theme of ['light', 'dark']) {
    test(`${mates}-member room, ${theme}`, async ({ page }) => {
      const errors = await open(page, fixture, theme);
      await page.screenshot({ path: `${OUT}/office-${mates}-${theme}.png` });
      expect(errors).toEqual([]);
      expect(await colours(page)).toBeGreaterThan(60);
      await expect(page.locator('.office')).toHaveClass(theme === 'dark' ? /night/ : /^(?!.*night)/);
      // one name tag per roommate plus the owner's, and the count of questions on a roommate's tag
      await expect(page.locator('.office-labels .tag:not(.sub)')).toHaveCount(mates + 1);
      expect(await overlaps(page)).toEqual([]);
      if (fixture === 'six') {
        await expect(page.locator('.office-labels .tag:not(.sub)', { hasText: 'Kai' }).locator('.need')).toHaveText('11');
        await expect(page.locator('.title')).toContainText('6 roommates · 10 helpers');
      }
    });
  }
}

test('zoomed out, the big room names only the roommates who are live, busy or need the owner', async ({ page }) => {
  await open(page, 'twenty', 'light');
  const hushed = page.locator('.office-labels .tag.hushed');
  expect(await hushed.count()).toBeGreaterThan(0);
  for (const t of await hushed.all()) await expect(t.locator('.need')).toHaveCount(0);
});

test('a ticker line opens its conversation', async ({ page }) => {
  await open(page, 'six', 'light');
  const first = page.locator('.ticker button').first();
  const from = await first.locator('b').innerText();
  await first.click();
  expect(await page.evaluate(() => (window as unknown as { opened?: string }).opened)).toBe(from);
});

test('reduced motion: the same frame shows nobody mid-walk', async ({ page }) => {
  await open(page, 'six', 'light', '&rm=1');
  await page.screenshot({ path: `${OUT}/office-6-light-calm.png` });
  await expect(page.locator('.office')).toHaveClass(/still/);
});

test('the list view shows the same room and moves a desk by keyboard', async ({ page }) => {
  await open(page, 'six', 'light');
  await page.getByRole('button', { name: 'List' }).click();
  const rows = page.locator('.list tbody tr');
  await expect(rows).toHaveCount(6);
  const ren = page.getByRole('button', { name: 'Ren', exact: true });
  // other rows name Ren under "Hears first": the row is the one whose button is Ren
  const desk = rows.filter({ has: ren }).locator('td').nth(4);
  await ren.focus();
  const before = await desk.innerText();
  await page.keyboard.press('ArrowLeft');
  await expect(page.locator('.list .live')).toContainText('Drop here and Ren hears');
  await page.keyboard.press('Enter');
  await expect(desk).toContainText('pinned');
  expect(await desk.innerText()).not.toBe(before);
  await page.screenshot({ path: `${OUT}/office-6-list.png` });
});

test('the page reaches no network: fetches are refused by its policy', async ({ page }) => {
  await open(page, 'six', 'light');
  const tries = await page.evaluate(async () => {
    const reach = (url: string) => fetch(url).then(() => 'reached', () => 'refused');
    return [await reach('/harness.html'), await reach('https://example.com/')];
  });
  expect(tries).toEqual(['refused', 'refused']);
});

test('without WebGL the list shows the room', async ({ page }) => {
  const errors = await open(page, 'six', 'light', '&nogl=1');
  await expect(page.locator('.list tbody tr')).toHaveCount(6);
  await expect(page.getByRole('alert')).toContainText("can't run here");
  // three.js reports the missing context itself; nothing else may fail
  expect(errors.filter((e) => !/Error creating WebGL context/.test(e))).toEqual([]);
});

test('a loom without the room map says so instead of failing', async ({ page }) => {
  await page.goto('/harness.html?page=office&fixture=six&theme=light&live=1&old=1');
  await expect(page.getByRole('alert')).toHaveText("Office needs loom's room map. Update loom to see the office.");
});

test('a hidden office stops drawing and reading, and catches up when shown', async ({ page }) => {
  await page.goto('/harness.html?page=office&fixture=six&theme=light&live=1');
  await expect(page.locator('.office[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  const state = () => page.evaluate(() => ({ drawn: (window as any).officePage.scene3d.drawn as number, calls: (window as any).bridgeCalls as number }));
  const hide = (hidden: boolean) =>
    page.evaluate((hidden) => {
      Object.defineProperty(document, 'visibilityState', { value: hidden ? 'hidden' : 'visible', configurable: true });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
  await hide(true);
  const before = await state();
  await page.waitForTimeout(3000);
  expect(await state()).toEqual(before);
  await hide(false);
  await expect.poll(async () => (await state()).calls).toBeGreaterThan(before.calls);
  await expect.poll(async () => (await state()).drawn).toBeGreaterThan(before.drawn);
});

test('200 helpers come and go and the GPU memory returns to where it was', async ({ page }) => {
  test.setTimeout(180_000);
  await page.goto('/harness.html?page=office&fixture=six&theme=light&live=1');
  await expect(page.locator('.office[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  const memory = () =>
    page.evaluate(() => {
      const st = (window as any).officePage.scene3d.stageForTests;
      // long enough for everyone who waved goodbye to walk out of the door
      for (let i = 0; i < 3600; i++) st.step(1 / 60);
      st.render();
      const m = st.renderer.info.memory;
      return { geometries: m.geometries as number, textures: m.textures as number, characters: st.characters as number };
    });
  const base = await memory();
  for (let i = 0; i < 200; i += 20) {
    await page.evaluate((from) => {
      const office = (window as any).officePage.scene3d;
      const st = office.stageForTests;
      const kinds = ['builder', 'reviewer', 'designer', 'researcher'];
      for (let k = from; k < from + 20; k++) {
        const who = `Kaze/${kinds[k % 4]}-${k}`;
        office.inject({ event: { kind: 'run.started', who } });
        for (let f = 0; f < 6; f++) st.step(1 / 60);
        st.render();
        office.inject({ event: { kind: 'run.ended', who } });
      }
    }, i);
  }
  expect(await memory()).toEqual(base);
});

test('the feed is read on a wake from the app, once for a burst, and the office comes to rest after', async ({ page }) => {
  await page.goto('/harness.html?page=office&fixture=six&theme=light&live=1');
  await expect(page.locator('.office[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  const reads = () => page.evaluate(() => ((window as any).bridgeLog as { op: string }[]).filter((c) => c.op === 'room.events').length);
  // nothing reads the feed on a timer of its own
  const quiet = await reads();
  await page.waitForTimeout(3_000);
  expect(await reads()).toBe(quiet);
  // a burst of wakes is one read, and the message plays out
  await page.evaluate(() => {
    const room = (window as any).fakeRoom;
    room.push({ kind: 'msg.sent', who: 'Kai', to: 'Ren', msg_kind: 'fyi', text: 'the build is green' });
    for (let i = 0; i < 5; i++) room.wake();
  });
  await expect.poll(reads).toBe(quiet + 1);
  await expect(page.locator('.office-labels .bubble.on')).toContainText('the build is green');
  await page.waitForTimeout(1_000);
  expect(await reads()).toBeLessThanOrEqual(quiet + 2);
  // under reduced motion the room comes to rest once the cue has played: no frame is asked for
  await page.evaluate(() => (window as any).officePage.setLook(false, true));
  await expect.poll(() => page.evaluate(() => (window as any).officePage.scene3d.frames.waiting as boolean), { timeout: 15_000 }).toBe(false);
});
