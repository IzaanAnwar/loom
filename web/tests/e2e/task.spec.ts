import { writeFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';
import { SESSION, loom, root, seeded, signIn } from './loom';

const s = seeded();

test('an owner task shows its full text, copies it as plain text and is answered in one click', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  writeFileSync(`${root}questions.md`, 'Hello,\n\n1. **Which value** for Hindi?\n2. Is KYC needed?\n\nThank you.\n');
  writeFileSync(`${root}runbook.md`, '## Steps\n\n- run `loom health`\n');
  const id = loom<{ id: string }>(
    ['decide', 'ask', 'Send these questions to support', `${s.retry} build`, '--kind', 'task',
      '--body-file', `${root}questions.md`, '--attach', `${root}runbook.md`, '--work', s.retry],
    { LOOM_SESSION: SESSION },
  ).id;
  await page.goto(signIn());
  await page.goto(`/decisions/${id}`);
  const item = page.locator(`[data-decision="${id}"]`);
  const body = item.locator('[data-task] .md.body').first();
  await expect(body.locator('strong')).toHaveText('Which value');
  await expect(body).toContainText('Is KYC needed?');
  await expect(item.locator('[data-file] .md')).toContainText('run loom health');

  await item.getByRole('button', { name: 'Copy' }).first().click();
  await expect(item.getByRole('button', { name: 'Copied' })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
    'Hello,\n\n1. Which value for Hindi?\n2. Is KYC needed?\n\nThank you.',
  );

  await item.getByLabel(`Note with the answer to ${id}`).fill('via the web form');
  await item.getByRole('button', { name: 'Sent', exact: true }).click();
  await expect(item).toContainText('Sent — via the web form');
  expect(loom<{ answer: string }>(['decide', 'show', id]).answer).toBe('Sent — via the web form');
});
