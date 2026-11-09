import { writeFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';
import { SESSION, loom, root, signIn } from './loom';

type Id = { work: { id: string } };
interface Shown {
  work: { horizon: string };
  children: { id: string }[];
}

test.describe.configure({ mode: 'serial' });

const ids = { epic: '', kid: '', target: '', decision: '' };

test.beforeAll(() => {
  const agent = { LOOM_SESSION: SESSION };
  ids.epic = loom<Id>(['work', 'new', 'Renewal reminders', '--repo', 'acme-app', '--type', 'feature', '--horizon', 'next']).work.id;
  ids.kid = loom<Id>(['work', 'new', 'Reminder schedule', '--repo', 'acme-cert-manager', '--type', 'feature', '--parent', ids.epic], agent).work.id;
  ids.target = loom<Id>(['work', 'new', 'Domain transfer lock', '--repo', 'acme-domains', '--type', 'feature', '--horizon', 'later']).work.id;
  writeFileSync(
    `${root}plan.toml`,
    '[[item]]\nkey = "lock"\ntitle = "Lock flag on the domain"\ntype = "feature"\n\n[[item]]\nkey = "ui"\ntitle = "Lock toggle"\ntype = "feature"\nblocked_by = ["lock"]\n',
  );
  ids.decision = loom<{ id: string }>(['work', 'decompose', ids.target, '--plan', `${root}plan.toml`, '--propose'], agent).id;
});

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
  await expect(page.getByRole('heading', { name: 'Needs you', exact: true })).toBeVisible();
});

test('the Roadmap shows epics with progress, an agent plan to approve, and the plan changes since you looked', async ({ page }) => {
  await page.goto('/roadmap');
  const next = page.getByRole('region', { name: 'Next' });
  const epic = next.locator(`[data-epic="${ids.epic}"]`);
  await expect(epic).toContainText('Renewal reminders');
  await expect(epic).toContainText('0 of 1 shipped');
  await expect(epic).toContainText('1 proposed');

  const changes = page.getByRole('region', { name: 'Plan changes since you looked' });
  await expect(changes).toContainText(ids.kid);
  await expect(page.locator('header.bar')).toContainText('since you looked');

  const proposal = page.getByRole('region', { name: 'Later' }).locator(`[data-proposal="${ids.decision}"]`);
  await expect(proposal).toContainText('Lock flag on the domain');
  await expect(proposal).toContainText('after lock');
  await proposal.getByRole('button', { name: 'Approve and create' }).click();
  await expect(proposal).toHaveCount(0);
  await expect.poll(() => loom<Shown>(['work', 'show', ids.target]).children.length).toBe(2);
  const d = loom<{ answer: string; answered_by: string }>(['decide', 'show', ids.decision]);
  expect(d).toMatchObject({ answer: 'Approve', answered_by: 'owner' });

  await changes.getByRole('button', { name: 'Mark seen' }).click();
  await expect(changes).toHaveCount(0);
});

test('promoting an epic puts it and its waiting children on now, as the owner', async ({ page }) => {
  await page.goto('/roadmap');
  const row = page.getByRole('region', { name: 'Next' }).locator(`[data-epic="${ids.epic}"]`);
  await row.getByRole('button', { name: 'Promote epic and 1 child' }).click();
  await expect(page.getByRole('region', { name: 'Now' }).locator(`[data-epic="${ids.epic}"]`)).toBeVisible();
  for (const id of [ids.epic, ids.kid]) {
    await expect.poll(() => loom<Shown>(['work', 'show', id]).work.horizon).toBe('now');
  }
});

test('the item page shows its progress above the sub-items', async ({ page }) => {
  await page.goto(`/work/${ids.epic}`);
  const props = page.getByRole('definition').filter({ hasText: 'of 1 shipped' });
  await expect(props).toContainText('0 of 1 shipped');
});

test('the Overview shows what moved, what is stuck, what ships next and the epics; g v and g a get there', async ({ page }) => {
  await page.keyboard.press('g');
  await page.keyboard.press('v');
  await expect(page).toHaveURL(/\/overview$/);
  await expect(page.getByRole('heading', { name: 'Moved', exact: true })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Needs attention', exact: true })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Ships next', exact: true })).toBeVisible();
  await expect(page.getByRole('list', { name: 'This week' })).toContainText('Waiting on you');
  const moved = page.getByRole('region', { name: 'Moved' });
  await expect(moved).toContainText('Renewal reminders');
  await expect(page.getByRole('region', { name: 'Epics' })).toContainText(ids.epic);

  await page.keyboard.press('g');
  await page.keyboard.press('a');
  await expect(page).toHaveURL(/\/roadmap$/);
});
