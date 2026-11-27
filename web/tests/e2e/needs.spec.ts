import { expect, test } from '@playwright/test';
import { SESSION, loom, seeded, signIn } from './loom';

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
});

const ask = (what: string, options: string[]) =>
  loom<{ id: string }>(
    ['decide', 'ask', what, `${what}?`, `the ${what.toLowerCase()} waits`, '--work', seeded().retry,
      '--situation', `Nobody has decided whether to ${what.toLowerCase()} yet`,
      ...options.flatMap((o) => ['--option', o, '--does', `${o.toLowerCase()} happens`])],
    { LOOM_SESSION: SESSION },
  ).id;

// CER-579: Needs you is a compact queue: ten asks fit on one laptop screen, j/k move, a number key answers.
test('ten open asks fit on one laptop screen and the keys answer them', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const topics = [
    'Rotate the staging signing keys', 'Archive invoices older than a year', 'Raise the webhook timeout',
    'Drop the legacy export endpoint', 'Pin the base image digest', 'Turn on weekly digest emails',
    'Move nightly backups to cold storage', 'Split the billing worker queue', 'Retire the beta onboarding banner',
    'Shorten session cookie lifetime',
  ];
  const ids = topics.map((t) => ask(t, ['Yes', 'No', 'Later']));
  await page.goto('/now');
  const last = page.locator(`[data-row="${ids[9]}"]`);
  await expect(last).toBeVisible();
  const box = await last.boundingBox();
  expect(box && box.y + box.height).toBeLessThanOrEqual(900);

  // The first row is selected; j moves to the next one, k back.
  const rows = page.locator('[data-row]');
  const firstId = await rows.first().getAttribute('data-row');
  await expect(page.locator(`[data-now="${firstId}"]`)).toBeVisible();
  await page.keyboard.press('j');
  const secondId = await rows.nth(1).getAttribute('data-row');
  await expect(page.locator(`[data-now="${secondId}"]`)).toBeVisible();
  await page.keyboard.press('k');
  await expect(page.locator(`[data-now="${firstId}"]`)).toBeVisible();
  await page.keyboard.press('j');

  // 2 answers the selected ask with its second option, and the next ask takes its place.
  const target = ids.includes(secondId!) ? secondId! : ids[1];
  if (target !== secondId) await page.locator(`[data-row="${target}"]`).click();
  // A number key right after the selection moved is ignored, so a doubled press never answers an unread ask.
  await page.keyboard.press('2');
  await expect(page.locator(`[data-row="${target}"]`)).toHaveCount(1);
  await page.waitForTimeout(800);
  await page.keyboard.press('2');
  await expect(page.locator(`[data-row="${target}"]`)).toHaveCount(0);
  expect(loom<{ answer: string }>(['decide', 'show', target]).answer).toBe('No');
  await expect(page.locator('[data-now]')).toHaveCount(1);
});
