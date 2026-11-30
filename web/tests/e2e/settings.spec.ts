import { expect, test } from '@playwright/test';
import { seeded, signIn } from './loom';

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
  await expect(page.getByRole('heading', { name: 'Needs you', exact: true })).toBeVisible();
});

test('Settings switches the theme and shows the config and the guard limits read-only', async ({ page }) => {
  await page.goto('/settings');
  const s = page.locator('[data-page="settings"]');
  await s.getByLabel('Dark').check();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await s.getByLabel('Match the system').check();
  await expect(page.locator('html')).not.toHaveAttribute('data-theme', /./);
  await expect(s.locator('[data-config]')).toContainText('loom.toml');
  await expect(s.locator('[data-guard]')).toContainText('Free disk');
  await expect(s.locator('[data-guard] input')).toHaveCount(0);
  const cap = s.locator('[data-capacity]');
  await cap.getByLabel('Builders at once').fill('5');
  await cap.getByRole('button', { name: 'Save limits' }).click();
  await expect(cap.getByLabel('Builders at once')).toHaveValue('5');
  await cap.getByLabel('Pool').fill('second-account');
  await cap.getByLabel('Sessions').fill('Yuki, Natsu');
  await cap.getByLabel('Never queued').fill('Natsu');
  await cap.getByRole('button', { name: 'Save pool' }).click();
  await expect(cap.locator('[data-pool="second-account"]')).toContainText('never queued: Natsu');
  await cap.locator('[data-pool="second-account"]').getByRole('button', { name: 'Remove' }).click();
  await expect(cap.locator('[data-pool]')).toHaveCount(0);
  await cap.getByLabel('Builders at once').fill('4');
  await cap.getByRole('button', { name: 'Save limits' }).click();
});

test('an unknown path shows a real not-found page, not Home', async ({ page }) => {
  await page.goto('/no-such-page');
  const nf = page.locator('[data-page="not-found"]');
  await expect(nf).toContainText('There is no page at /no-such-page');
  await nf.getByRole('link', { name: 'Go to Home' }).click();
  await expect(page).toHaveURL('/');
});

const PAGES = [
  '/', '/needs', '/now', '/rules', `/work/${seeded().alerts}`, '/overview', '/my', '/team', '/feed', '/progress', '/agents', '/coord', '/room', '/board', '/roadmap',
  '/planned', '/releases', '/train', '/insights', '/mistakes', '/review', '/settings', '/no-such-page',
];

test('no page scrolls sideways on a 390px phone', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const wide: string[] = [];
  for (const path of PAGES) {
    await page.goto(path);
    await page.locator('main').first().waitFor();
    await page.waitForTimeout(400);
    const over = await page.evaluate(() =>
      [document.documentElement, document.querySelector('.main-pane')]
        .filter((el): el is Element => !!el)
        .map((el) => el.scrollWidth - el.clientWidth)
        .reduce((a, b) => Math.max(a, b), 0),
    );
    if (over > 1) {
      const culprits = await page.evaluate(() => {
        const vw = document.documentElement.clientWidth;
        return [...document.querySelectorAll('.main-pane *')]
          .filter((el) => el.getBoundingClientRect().right > vw + 1)
          .filter((el) => (el.parentElement?.getBoundingClientRect().right ?? 0) <= vw + 1)
          .slice(0, 3)
          .map((el) => `${el.tagName.toLowerCase()}.${[...el.classList].join('.')}`);
      });
      wide.push(`${path} +${over}px (${culprits.join(', ')})`);
    }
  }
  expect(wide).toEqual([]);
});

test('Settings has the team room switches, each on by default, and turning one off is recorded', async ({ page }) => {
  await page.goto('/settings');
  const team = page.locator('[data-team-switches]');
  for (const name of ['Asks from teammates', 'Hand-overs and assignments', 'Secrets from teammates', 'Files from teammates']) {
    await expect(team.getByRole('switch', { name: new RegExp(name) })).toBeChecked();
  }
  const secrets = team.getByRole('switch', { name: /Secrets from teammates/ });
  await secrets.uncheck({ force: true });
  await expect(secrets).not.toBeChecked();
  await expect(team).toContainText('set by');
  await secrets.check({ force: true });
  await expect(secrets).toBeChecked();
});
