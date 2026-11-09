import { expect, test } from '@playwright/test';
import { signIn } from './loom';

test('the Review page shows each layer and saves a board layer for a repo with no REVIEW.md', async ({ page }) => {
  await page.goto(signIn());
  await page.goto('/review');
  const tabs = page.getByRole('tablist', { name: 'Repos' });
  await tabs.getByRole('tab', { name: /^cm/ }).click();
  const cm = page.locator('[data-review="cm"]');
  await expect(cm).toContainText('What failure looks like here');
  await expect(cm).toContainText('A quote that differs from the charge.');
  await expect(cm).toContainText('change it with a PR');
  await expect(cm.getByText('when the PR changes these paths')).toBeVisible();

  await tabs.getByRole('tab', { name: /^app/ }).click();
  const app = page.locator('[data-review="app"]');
  await expect(app).toContainText('loom default');
  await app.getByRole('button', { name: 'Add rules' }).click();
  await app.getByRole('textbox', { name: 'Board layer for app' }).fill('## Money\n- A price shown that the checkout does not charge.');
  await app.getByPlaceholder('What this change fixes, for the history').fill('first rules');
  await app.getByRole('button', { name: 'Save v1' }).click();
  await expect(app).toContainText('A price shown that the checkout does not charge.');
  await expect(tabs.getByRole('tab', { name: /^app/ })).toContainText('board v1');
  await expect(app).toContainText('Board history · 1 version');
});
