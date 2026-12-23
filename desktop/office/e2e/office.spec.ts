import { expect, test, type Page } from '@playwright/test';

// Fixed rooms, one frozen frame each: the 6-session room and the 20-session room, light and dark. The frames are
// saved for review; the checks are what must hold on any GPU (pixel-exact baselines differ between GPUs).
const OUT = process.env.LOOM_OFFICE_SHOTS ?? 'test-results/office';

async function open(page: Page, fixture: string, theme: string, extra = '') {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  await page.goto(`/harness.html?fixture=${fixture}&theme=${theme}&at=8${extra}`);
  await expect(page.locator('.office[data-ready="true"]')).toBeVisible({ timeout: 30_000 });
  return errors;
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
      if (fixture === 'six') {
        await expect(page.locator('.office-labels .tag:not(.sub)', { hasText: 'Kai' }).locator('.need')).toHaveText('11');
        await expect(page.locator('.title')).toContainText('6 roommates · 10 helpers');
      }
    });
  }
}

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
  await ren.focus();
  const before = await rows.filter({ hasText: 'Ren' }).locator('td').nth(4).innerText();
  await page.keyboard.press('ArrowLeft');
  await expect(page.locator('.list .live')).toContainText('Drop here and Ren hears');
  await page.keyboard.press('Enter');
  await expect(rows.filter({ hasText: 'Ren' }).locator('td').nth(4)).toContainText('pinned');
  expect(await rows.filter({ hasText: 'Ren' }).locator('td').nth(4).innerText()).not.toBe(before);
  await page.screenshot({ path: `${OUT}/office-6-list.png` });
});
