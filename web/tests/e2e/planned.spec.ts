import { expect, test } from '@playwright/test';
import { SESSION, loom, seeded, signIn } from './loom';

interface Ev {
  type: string;
  source: string;
  actor_id: string;
  data: Record<string, unknown>;
}

const s = seeded();

test.describe.configure({ mode: 'serial' });

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
  await expect(page.getByRole('heading', { name: 'Needs you', exact: true })).toBeVisible();
});

test('Planned holds next and later; N puts an item on the board as the owner', async ({ page }) => {
  await page.goto('/board');
  await expect(page.locator(`[data-card="${s.alerts}"]`)).toBeVisible();
  await expect(page.locator(`[data-card="${s.planned}"]`)).toHaveCount(0);

  await page.goto('/planned');
  const next = page.getByRole('region', { name: 'Next' });
  const later = page.getByRole('region', { name: 'Later' });
  await expect(next.locator(`[data-card="${s.planned}"]`)).toContainText('Export alerts to CSV');
  await expect(later.locator(`[data-card="${s.someday}"]`)).toBeVisible();
  await expect(page.getByRole('region', { name: 'Untriaged GitHub issues' })).toContainText('Every open issue has an item.');

  await next.locator(`[data-card="${s.planned}"]`).focus();
  await page.keyboard.press('n');
  await expect(next.locator(`[data-card="${s.planned}"]`)).toHaveCount(0);
  await expect.poll(() => loom<{ work: { horizon: string } }>(['work', 'show', s.planned]).work.horizon).toBe('now');
  const ev = loom<{ events: Ev[] }>(['work', 'show', s.planned]).events.find((e) => e.type === 'work.planned');
  expect(ev).toMatchObject({ source: 'ui', actor_id: 'owner', data: { from: 'next', to: 'now' } });

  await page.goto('/board');
  await expect(page.locator(`[data-column="planned"] [data-card="${s.planned}"]`)).toBeVisible();
});

test('the handoff is pinned on the item page and the owner can edit it', async ({ page }) => {
  loom(['work', 'handoff', s.alerts, '-m', 'Where: tests green. Next: open the PR.'], { LOOM_SESSION: SESSION });
  await page.goto(`/work/${s.alerts}`);
  const h = page.getByRole('region', { name: 'Handoff' });
  await expect(h).toContainText('Where: tests green. Next: open the PR.');
  await expect(h).toContainText('v1');
  await h.getByRole('button', { name: 'Edit' }).click();
  await page.getByRole('textbox', { name: 'Handoff note' }).fill('Owner: hold the merge until Friday.');
  await h.getByRole('button', { name: 'Save' }).click();
  await expect(h).toContainText('Owner: hold the merge until Friday.');
  await expect(h).toContainText('v2');
  const now = loom<{ body_md: string; updated_by: string; version: number }>(['work', 'handoff', s.alerts]);
  expect(now).toMatchObject({ body_md: 'Owner: hold the merge until Friday.', updated_by: 'owner', version: 2 });
});

test('the owner messages a session from its page; it lands in that session as the owner', async ({ page }) => {
  await page.goto(`/sessions/${SESSION}`);
  await page.getByLabel(/Message /).fill('Stop after this PR, please.');
  await page.getByRole('button', { name: 'Send' }).click();
  await expect(page.getByRole('region', { name: 'Messages' })).toContainText('Stop after this PR, please.');
  const unread = loom<{ from_actor: string; text: string }[]>(['room', 'read'], { LOOM_SESSION: SESSION });
  expect(unread.at(-1)).toMatchObject({ from_actor: 'owner', text: 'Stop after this PR, please.' });
});

test('on demo data the board says so on every page and links to GitHub nowhere', async ({ page }) => {
  await page.route('**/api/home', async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...(await res.json()), demo: true } });
  });
  await page.goto('/planned');
  const banner = page.locator('[data-demo]');
  await expect(banner).toContainText('Demo data, not your real board');
  await page.goto('/team');
  await expect(banner).toBeVisible();
  await expect(page.locator('a[href*="github.com"]')).toHaveCount(0);
});
