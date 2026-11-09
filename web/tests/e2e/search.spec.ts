import { expect, test } from '@playwright/test';
import { seeded, signIn } from './loom';

const s = seeded();

test.describe.configure({ mode: 'serial' });

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
  await expect(page.getByRole('heading', { name: 'Needs you', exact: true })).toBeVisible();
});

test('⌘K finds an item by a word in its body, says where it matched, and opens it', async ({ page }) => {
  await page.keyboard.press('ControlOrMeta+k');
  const palette = page.getByRole('dialog', { name: 'Search and commands' });
  const input = palette.getByRole('combobox');
  await input.fill('owners email');
  const top = palette.getByRole('option', { selected: true });
  await expect(top).toContainText('Expiring-certificate alerts', { timeout: 15000 });
  await expect(top).toContainText('Top hit');
  await expect(top).toContainText('Expiring-certificate alerts');
  await expect(top).toContainText('body ·');
  await expect(top.locator('b').first()).toHaveText(/owners/i);
  await page.keyboard.press('Enter');
  await expect(palette).toBeHidden();
  await expect(page.locator(`[data-peek="${s.alerts}"]`)).toBeVisible();
});

test('/search shows every group and its chips; a chip removes its filter', async ({ page }) => {
  await page.goto('/search?q=' + encodeURIComponent('alerts type:items'));
  await expect(page.getByRole('region', { name: 'Top hit' })).toContainText('alerts', { timeout: 15000 });
  const chip = page.getByRole('button', { name: /type: items/ });
  await expect(chip).toBeVisible();
  await chip.click();
  await expect(page.getByRole('textbox', { name: 'Search' })).toHaveValue('alerts');
  await expect(page).toHaveURL(/\/search\?q=alerts$/);
});

test('an exact id jumps; nonsense finds nothing', async ({ page }) => {
  await page.keyboard.press('ControlOrMeta+k');
  const palette = page.getByRole('dialog', { name: 'Search and commands' });
  const input = palette.getByRole('combobox');
  await input.fill(s.retry);
  await expect(palette.getByRole('option', { selected: true })).toContainText(s.retry);
  await input.fill('purple elephant invoice');
  await expect(palette).toContainText('No matches for "purple elephant invoice"');
});
