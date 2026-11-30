import { expect, test, type Page } from '@playwright/test';
import fixture from '../../src/lib/hub-fixture.json' with { type: 'json' };
import * as demo from './demo';

/** The hub pages on the demo team. SCREENS=<dir> also saves a screenshot of each page for design review. */
const SCREENS = process.env.SCREENS;

async function mock(page: Page, writes: { method: string; path: string; body: unknown }[] = []) {
  await page.clock.setFixedTime(new Date('2026-12-01T10:00:00Z'));
  await page.route('**/hub/api/**', async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.replace('/hub/api/', '');
    if (path === 'charts') return route.fulfill({ json: fixture.charts });
    if (req.method() !== 'GET') {
      writes.push({ method: req.method(), path, body: req.postDataJSON() });
      const id = path.startsWith('outcomes/') ? path.split('/')[1] : 'TEAM-12';
      const made = { ...demo.board.cards[0], id, title: 'Made', modules: [], parent: null };
      return route.fulfill({ json: path.endsWith('/split') ? [made] : made });
    }
    const data: Record<string, unknown> = {
      me: demo.me,
      cards: demo.board,
      overview: demo.overview,
      people: demo.people,
      tokens: demo.tokens,
      sealed: demo.sealed,
      report: demo.report,
    };
    return path in data ? route.fulfill({ json: data[path] }) : route.fulfill({ status: 404, json: { error: { message: 'not found' } } });
  });
}

async function shot(page: Page, name: string) {
  if (SCREENS) await page.screenshot({ path: `${SCREENS}/${name}.png` });
}

test('overview answers on one screen', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#overview');
  const main = page.locator('.main-pane');
  for (const text of ['Invoice PDF footer', 'Reminder email templates', 'Send the 1-day reminder by SMS too?', 'mail provider raising the send limit', 'acme-app', '$39.20']) {
    await expect(main.getByText(text).first()).toBeVisible();
  }
  await expect(main.locator('[data-features]').getByText('Renewals reminders')).toBeVisible();
  await shot(page, 'overview');
});

test('board: six fact columns, modules on feature cards, swimlanes, list, filters, panel', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#board');
  for (const col of ['Shaping', 'Building', 'Waiting', 'On QA', 'Verified', 'Shipped']) await expect(page.locator('.colhead', { hasText: col })).toBeVisible();
  const feature = page.locator('[data-card="TEAM-4"]');
  await expect(feature.getByRole('list', { name: 'Modules' }).getByRole('listitem')).toHaveCount(2);
  await expect(page.locator('[data-column="waiting"] [data-card="TEAM-6"]')).toBeVisible();
  await expect(page.locator('.colhead', { hasText: 'Shipped' })).toBeInViewport();
  await shot(page, 'board-kanban');
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.waitForTimeout(300);
  await shot(page, 'board-kanban-dark');
  await page.emulateMedia({ colorScheme: 'light' });

  await page.getByLabel('Swimlanes').selectOption('person');
  await expect(page.locator('.lane', { hasText: 'Ana' })).toBeVisible();
  await shot(page, 'board-swimlanes');
  await page.getByLabel('Swimlanes').selectOption('none');

  await page.getByLabel('Filter by person').selectOption('bo');
  await expect(page.locator('[data-card]')).toHaveCount(2);
  await page.getByRole('button', { name: 'Clear' }).click();

  await page.getByRole('button', { name: 'List' }).click();
  await expect(page.getByRole('listitem').filter({ hasText: 'Two-factor sign-in' })).toBeVisible();
  await shot(page, 'board-list');
  await page.getByRole('button', { name: 'Board' }).click();

  await page.locator('[data-card="TEAM-6"] .title').click();
  const panel = page.locator('[data-hub-panel="TEAM-6"]');
  for (const text of ['Parts by stage', 'Likely done', 'Waiting on', 'Pull requests', 'History', 'Few finished items']) await expect(panel.getByText(text).first()).toBeVisible();
  await expect(panel.getByText('#12')).toBeVisible();
  await page.waitForTimeout(400);
  await shot(page, 'card-panel');
  await page.keyboard.press('Escape');
  await expect(panel).toBeHidden();

  await page.locator('[data-card="TEAM-10"]').first().focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('[data-hub-panel="TEAM-10"]')).toBeVisible();
});

test('create a feature, split it into modules and assign each', async ({ page }) => {
  const writes: { method: string; path: string; body: unknown }[] = [];
  await mock(page, writes);
  await page.goto('/hub/#board');
  await page.getByRole('button', { name: 'New feature' }).click();
  const dialog = page.getByRole('dialog', { name: 'New feature' });
  await dialog.getByRole('textbox', { name: 'Feature name' }).fill('Saved searches');
  await dialog.getByLabel('Owner').selectOption('ana');
  await page.getByRole('button', { name: 'Add a module' }).click();
  await page.getByLabel('Module 1', { exact: true }).fill('Search API');
  await page.getByLabel('Module 1 person').selectOption('bo');
  await page.getByRole('button', { name: 'Add a module' }).click();
  await page.getByLabel('Module 2', { exact: true }).fill('Search page');
  await page.getByLabel('Module 2 person').selectOption('dee');
  await shot(page, 'new-feature');
  await page.getByRole('button', { name: 'Create feature' }).click();
  await expect.poll(() => writes.length).toBe(2);
  expect(writes[0]).toMatchObject({ method: 'POST', path: 'outcomes', body: { title: 'Saved searches', assignee: 'ana' } });
  expect(writes[1]).toMatchObject({
    path: 'outcomes/TEAM-12/split',
    body: { modules: [{ title: 'Search API', assignee: 'bo' }, { title: 'Search page', assignee: 'dee' }] },
  });
});

test('people: commitments, waits, live sessions, other work', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#people');
  const main = page.locator('.main-pane');
  for (const text of ['Ana', 'Renewals reminders', 'ENG-31 merged', 'Flaky date test in billing', 'Upgrade the test runner']) await expect(main.getByText(text).first()).toBeVisible();
  await shot(page, 'people');
});

test('inbox and settings', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#inbox');
  await expect(page.getByText('Staging database password')).toBeVisible();
  await shot(page, 'inbox');
  await page.goto('/hub/#settings');
  await expect(page.getByText('Work laptop')).toBeVisible();
  await expect(page.getByRole('link', { name: 'Settings' })).toHaveAttribute('aria-current', 'page');
  await expect(page.getByRole('link', { name: 'Inbox' })).not.toHaveAttribute('aria-current', 'page');
  await expect(page.getByText('[link.private]')).toBeVisible();
  await shot(page, 'settings');
});

test('insights mounts the team charts', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#insights');
  await expect(page.locator('.main-pane h1')).toBeVisible();
  await shot(page, 'insights');
});
