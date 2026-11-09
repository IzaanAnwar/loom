import { expect, test } from '@playwright/test';
import { signIn } from './loom';

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
  await page.goto('/insights');
  await expect(page).toHaveURL('/insights');
  await page.getByText('Every measure').click();
  await expect(page.getByRole('heading', { name: 'KPIs', level: 2 })).toBeVisible();
});

test('the KPI page lists every class and holds back the release KPIs', async ({ page }) => {
  for (const name of ['Delivery', 'Quality', 'Agent effectiveness', 'Human load', 'Economics']) {
    await expect(page.getByRole('heading', { name, level: 2 })).toBeVisible();
  }
  const prod = page.locator('li', { hasText: 'Lead time, created to prod' });
  await expect(prod).toContainText('Shows once 3 releases exist (0 so far).');
  await expect(page.getByText('never a person')).toBeVisible();
});

test('grouping by agent type regroups the runs', async ({ page }) => {
  const row = page.locator('li', { hasText: 'Runs retrying a failed, lost, killed or interrupted run' });
  await expect(row).not.toContainText('main');
  await page.getByLabel('Group by').selectOption('agent_type');
  await expect(row).toContainText('main');
});

test('the API refuses a grouping by person', async ({ page }) => {
  const res = await page.request.get('/api/kpi?by=actor');
  expect(res.status()).toBe(400);
  expect((await res.json()).error.message).toContain('never grouped by person');
});
