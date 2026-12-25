import { expect, test, type Page } from '@playwright/test';

// The town played as the owner plays it, on a town shaped like his (12 homes, 55 helpers, 9 repos, four with
// nobody home, 11 questions): every control does what its hint says, every view shows what its name says.
const OUT = process.env.OFFICE_SHOTS ?? 'shots/town';

async function open(page: Page, query = 'town=owner&theme=light') {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  await page.goto(`/harness.html?${query}`);
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  // past the opening ease
  await expect.poll(() => page.evaluate(() => !(window as any).townPage.stage.fly)).toBe(true);
  await settle(page);
  return errors;
}

async function settle(page: Page, frames = 40) {
  await page.evaluate(
    (n) =>
      new Promise<void>((done) => {
        let i = 0;
        const step = () => (++i > n ? done() : requestAnimationFrame(step));
        requestAnimationFrame(step);
      }),
    frames,
  );
}

/** Where the camera looks and from how far, and which way it faces. */
const cam = (page: Page) =>
  page.evaluate(() => {
    const s = (window as any).townPage.stage;
    const t = s.controls.target,
      p = s.camera.position;
    return { x: t.x as number, z: t.z as number, d: s.camDistance as number, az: Math.atan2(p.x - t.x, p.z - t.z) };
  });

const bar = (page: Page) => page.locator('.view-bar nav').innerText().then((t) => t.replace(/\s+/g, ' ').trim());

/** A point on open ground: the sea's edge, clear of every label. */
async function ground(page: Page): Promise<[number, number]> {
  return page.evaluate(() => {
    for (let y = 820; y > 300; y -= 20)
      for (let x = 200; x < 1200; x += 40) {
        const el = document.elementFromPoint(x, y);
        if (el?.classList.contains('town-canvas') && (window as any).townPage.stage.ground(x, y)) return [x, y] as [number, number];
      }
    return [720, 500] as [number, number];
  });
}

test('the whole town fits on the first screen: every street named, nobody home shown as who worked there last', async ({ page }) => {
  const errors = await open(page);
  const names = ['pki-infra', 'loom', 'pki-app', 'pki-agent', 'columnardb', 'domains', 'landing', 'notifier', 'engineering'];
  for (const n of names) {
    const box = (await page.locator('.district', { has: page.locator('.name', { hasText: new RegExp(`^${n}$`) }) }).boundingBox())!;
    expect(box && box.x >= 0 && box.y >= 0 && box.x + box.width <= 1440 && box.y + box.height <= 900, `${n} is on screen`).toBe(true);
  }
  await expect(page.locator('.district.quiet', { hasText: 'landing' })).toContainText('last worked: Shiro · 5 d ago');
  // every live home has its people drawn from the first look
  const tiers = await page.evaluate(() => [...(window as any).townPage.stage.spec.residents.values()].map((n: any) => n.lod as number));
  expect(tiers.length, 'everyone but the dark home').toBeGreaterThan(60);
  expect(tiers.every((l) => l >= 1), 'each drawn as a figure, none as a window').toBe(true);
  // the sky is clear: no CI refused, no rain
  await expect(page.locator('.top-bar .wx')).toHaveText('Clear · disk 6 GB');
  await expect(page.locator('.top-bar .needpill')).toHaveText('11 need you');
  await page.screenshot({ path: `${OUT}/play-city.png` });
  expect(errors).toEqual([]);
});

test('drag on the ground moves the camera, and so does a drag that starts on a label', async ({ page }) => {
  await open(page);
  const [x, y] = await ground(page);
  const a = await cam(page);
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x - 250, y - 120, { steps: 10 });
  await page.mouse.up();
  await settle(page);
  const b = await cam(page);
  expect(Math.hypot(b.x - a.x, b.z - a.z), 'the drag pans').toBeGreaterThan(10);
  expect(Math.abs(b.az - a.az), 'a plain drag never turns').toBeLessThan(0.01);
  const label = (await page.locator('.district .name', { hasText: /^pki-app$/ }).boundingBox())!;
  await page.mouse.move(label.x + 8, label.y + 6);
  await page.mouse.down();
  await page.mouse.move(label.x + 200, label.y + 90, { steps: 10 });
  await page.mouse.up();
  await settle(page);
  const c = await cam(page);
  expect(Math.hypot(c.x - b.x, c.z - b.z), 'a drag from a label pans too').toBeGreaterThan(10);
  await expect(page.locator('.panel.open'), 'a drag is not a click').toHaveCount(0);
});

test('scroll zooms toward the cursor; ⌥ drag turns', async ({ page }) => {
  await open(page);
  const [x, y] = await ground(page);
  const a = await cam(page);
  await page.mouse.move(x, y);
  for (let i = 0; i < 5; i++) await page.mouse.wheel(0, -200);
  await settle(page, 60);
  const b = await cam(page);
  expect(b.d, 'closer').toBeLessThan(a.d * 0.8);
  expect(Math.hypot(b.x - a.x, b.z - a.z), 'towards where the cursor is').toBeGreaterThan(3);
  await page.keyboard.down('Alt');
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 150, y, { steps: 8 });
  await page.mouse.up();
  await page.keyboard.up('Alt');
  await settle(page);
  const c = await cam(page);
  expect(Math.abs(c.az - b.az), 'the camera turned').toBeGreaterThan(0.3);
});

test('holding W, the arrows, Q and E move and turn the camera; letting go stops it', async ({ page }) => {
  await open(page);
  const hold = async (key: string, ms = 500) => {
    await page.keyboard.down(key);
    await page.waitForTimeout(ms);
    await page.keyboard.up(key);
    await settle(page, 10);
  };
  const a = await cam(page);
  await hold('w');
  const b = await cam(page);
  expect(b.z, 'W goes north').toBeLessThan(a.z - 5);
  await hold('ArrowRight');
  const c = await cam(page);
  expect(Math.hypot(c.x - b.x, c.z - b.z), 'Right moves').toBeGreaterThan(5);
  await hold('q');
  const d = await cam(page);
  expect(Math.abs(d.az - c.az), 'Q turns').toBeGreaterThan(0.2);
  await hold('e');
  const e = await cam(page);
  expect(Math.abs(e.az - d.az), 'E turns back').toBeGreaterThan(0.2);
  await settle(page, 20);
  const f = await cam(page);
  expect(Math.hypot(f.x - e.x, f.z - e.z), 'stopped once let go').toBeLessThan(0.5);
});

test('a double click glides there; the bar names where the camera is and takes it back', async ({ page }) => {
  await open(page);
  await expect.poll(() => bar(page)).toBe('Town');
  const label = (await page.locator('.district .name', { hasText: /^pki-infra$/ }).boundingBox())!;
  const a = await cam(page);
  await page.mouse.dblclick(label.x + label.width / 2, label.y - 60);
  await expect.poll(() => page.evaluate(() => !(window as any).townPage.stage.fly)).toBe(true);
  await settle(page);
  expect((await cam(page)).d).toBeLessThan(a.d * 0.7);
  await page.keyboard.press('2');
  await expect.poll(() => bar(page)).toBe('Town › pki-infra');
  await page.keyboard.press('3');
  await expect.poll(() => bar(page)).toBe('Town › pki-infra › Kai’s home');
  await page.locator('.view-bar .crumb', { hasText: 'pki-infra' }).click();
  await expect.poll(() => bar(page)).toBe('Town › pki-infra');
  await page.locator('.view-bar .crumb', { hasText: 'Town' }).click();
  await expect.poll(() => bar(page)).toBe('Town');
});

test('1, 2 and 3 work while a street card is open, and the street view shows its tower and crane beside the card', async ({ page }) => {
  await open(page);
  await page.locator('.district .name', { hasText: /^pki-infra$/ }).click();
  await expect(page.locator('.panel.open')).toContainText('22 floors: shipped this month');
  await expect.poll(() => bar(page)).toBe('Town › pki-infra');
  // the tower's top and every home of the street are on screen, left of the card
  const inView = await page.evaluate(() => {
    const p = (window as any).townPage;
    const s = p.stage,
      m = p.model;
    const d = m.districts.get('pki-infra');
    const card = document.querySelector('.panel.open')!.getBoundingClientRect();
    const pts = m.homesIn('pki-infra').map((r: any) => [r.lot.x, 2, r.lot.z]);
    // the tower stands at the street's outer end
    const side = d.x < 0 ? -1 : 1;
    const tx = d.x + side * (d.lots * 10.5 + 11) / 2 - side * 5.5;
    const top = 1.875 + d.shipped * 0.625 + 6;
    return pts.concat([[tx, top, d.z - 3.6]]).map(([x, y, z]: number[]) => {
      const v = new (s.camera.position.constructor)(x, y, z).project(s.camera);
      const px = ((v.x + 1) / 2) * innerWidth,
        py = ((1 - v.y) / 2) * innerHeight;
      return px > 0 && px < card.left && py > 0 && py < innerHeight;
    });
  });
  expect(inView.every(Boolean), JSON.stringify(inView)).toBe(true);
  await page.screenshot({ path: `${OUT}/play-street-card.png` });
  await page.keyboard.press('3');
  await expect.poll(() => bar(page)).toBe('Town › pki-infra › Kai’s home');
  await page.keyboard.press('2');
  await expect.poll(() => bar(page)).toBe('Town › pki-infra');
  await page.keyboard.press('1');
  await expect.poll(() => bar(page)).toBe('Town');
  // an item on the crane opens in the app
  await page.locator('.panel.open .law', { hasText: 'PKI-900' }).click();
  await expect.poll(() => page.evaluate(() => (window as any).fakeTown.args['town.clear'])).toEqual({ op: 'work.get', args: { id: 'PKI-900' } });
});

test('⌘K lists who and where first, moves with the arrows, completes with Tab, opens with Return', async ({ page }) => {
  await open(page);
  await page.keyboard.press('Meta+k');
  const rows = page.locator('[role=option]');
  await expect(rows.first()).toContainText('Kai');
  await expect(rows.nth(1)).toContainText('Shiro');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await expect(page.locator('[role=option][aria-selected=true]')).toContainText('Haru');
  await page.keyboard.press('ArrowUp');
  await expect(page.locator('[role=option][aria-selected=true]')).toContainText('Shiro');
  await page.keyboard.press('Tab');
  await expect(page.locator('.command input')).toHaveValue('Shiro');
  await page.keyboard.press('Enter');
  await expect(page.locator('.command')).toBeHidden();
  await expect.poll(() => bar(page)).toBe('Town › pki-app › Shiro’s home');
  // the town's settings come last, marked as settings
  await page.keyboard.press('Meta+k');
  await page.keyboard.type('graphics');
  await expect(rows.first()).toContainText('Settings');
  await page.keyboard.press('Escape');
  await expect(page.locator('.command')).toBeHidden();
});

test('Esc closes the top thing, every time, and with nothing open goes to the app, never the window', async ({ page }) => {
  await open(page);
  const esc = () =>
    page.evaluate(() => {
      const e = new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true, cancelable: true });
      document.body.dispatchEvent(e);
      return e.defaultPrevented;
    });
  await page.keyboard.press('Meta+k');
  expect(await esc()).toBe(true);
  await expect(page.locator('.command')).toBeHidden();
  await page.locator('.district .name', { hasText: /^loom$/ }).click();
  await expect(page.locator('.panel.open')).toBeVisible();
  expect(await esc()).toBe(true);
  await expect(page.locator('.panel.open')).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).escaped ?? 0)).toBe(0);
  expect(await esc()).toBe(true);
  expect(await page.evaluate(() => (window as any).escaped)).toBe(1);
});

test('who has questions sits at its desk with a hand up; idle helpers have a coffee; the door counts them all', async ({ page }) => {
  await open(page);
  const poses = await page.evaluate(() => {
    const spec = (window as any).townPage.stage.spec.residents;
    const of = (id: string) => spec.get(`res:${id}`)?.pose;
    const coffee = [...spec.values()].filter((n: any) => n.pose === 'coffee').length;
    return { kai: of('s-kai'), shiro: of('s-shiro'), haru: of('s-haru'), sora: of('s-sora'), coffee };
  });
  expect(poses).toMatchObject({ kai: 'raise', shiro: 'raise', haru: 'raise', sora: 'type' });
  expect(poses.coffee).toBeGreaterThan(0);
  await expect(page.locator('.lm', { hasText: 'Your door' })).toContainText('11 need you');
  await page.locator('.lm', { hasText: 'Your door' }).click();
  await expect(page.locator('.panel.open')).toContainText('Apply the staging plan for PKI-412?');
});

test('a message across the town: the speaker walks over, then its words show over its head', async ({ page }) => {
  await open(page);
  await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'district', id: 'pki-infra' }, true));
  await settle(page);
  const start = await page.evaluate(() => {
    const n = (window as any).townPage.stage.spec.residents.get('res:s-sora');
    return [n.x, n.z];
  });
  await page.evaluate(() => (window as any).fakeTown.push([{ op: 'cue', c: { k: 'talk', from: 's-sora', to: 's-shiro', id: 'M-1', kind: 'ask', text: 'Is the issuer ready?' } }]));
  await expect.poll(() => page.evaluate(() => [...((window as any).townPage.stage.people.walkers?.() ?? [])].some((w: any) => w.id === 's-sora'))).toBe(true);
  await expect(page.locator('.tag .say-bubble', { hasText: 'Is the issuer ready?' })).toBeVisible({ timeout: 8000 });
  const there = await page.evaluate(() => {
    const n = (window as any).townPage.stage.spec.residents.get('res:s-sora');
    return [n.x, n.z, n.pose];
  });
  expect(Math.hypot(there[0] - start[0], there[1] - start[1])).toBeGreaterThan(20);
  expect(there[2]).toBe('talk');
});

test('beside the app’s dock: a click on a resident opens its conversation, and its card makes room for it', async ({ page }) => {
  await open(page, 'town=owner&theme=light&dock=1');
  await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'home', id: 's-kai' }, true));
  await settle(page, 60);
  await page.locator('.tag', { hasText: 'Kai' }).first().click();
  await expect.poll(() => page.evaluate(() => (window as any).opened)).toBe('s-kai');
  await expect(page.locator('.panel.open.left')).toBeVisible();
  await expect(page.locator('.panel.open')).not.toContainText('Talk to Kai');
  // the app picks a conversation: the town goes to its resident without asking back
  await page.evaluate(() => ((window as any).opened = undefined));
  await page.evaluate(() => (window as any).townPage.focus('s-haru'));
  await expect.poll(() => bar(page)).toBe('Town › loom › Haru’s home');
  expect(await page.evaluate(() => (window as any).opened)).toBeUndefined();
});

test('in a street, a home dragged onto another lot swaps with it in loom', async ({ page }) => {
  await open(page);
  await page.evaluate(() => (window as any).townPage.stage.go({ kind: 'district', id: 'loom' }, true));
  await settle(page, 60);
  await expect(page.locator('.view-bar .hint')).toContainText('drag a home to move it');
  const at = await page.evaluate(() => {
    const p = (window as any).townPage;
    const s = p.stage;
    const homes = p.model.homesIn('loom');
    const px = (r: any) => {
      const v = new (s.camera.position.constructor)(r.lot.x, 1.2, r.lot.z - 0.4).project(s.camera);
      return [((v.x + 1) / 2) * innerWidth, ((1 - v.y) / 2) * innerHeight];
    };
    return { ids: homes.map((r: any) => r.id), from: px(homes[0]), to: px(homes[1]) };
  });
  await page.mouse.move(at.from[0], at.from[1]);
  await page.mouse.down();
  await page.mouse.move(at.to[0], at.to[1], { steps: 12 });
  await page.mouse.up();
  await expect.poll(() => page.evaluate(() => (window as any).fakeTown.args['town.pin']?.resident)).toBe(at.ids[0]);
  await expect.poll(() => page.evaluate(() => (window as any).townPage.model.homesIn('loom')[1].id)).toBe(at.ids[0]);
});
