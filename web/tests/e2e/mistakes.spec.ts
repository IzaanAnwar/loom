import { execFileSync } from 'node:child_process';
import { expect, test } from '@playwright/test';
import { SESSION, bin, env, loom, signIn } from './loom';

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
});

test('the Mistakes page shows what hooks saw and what people wrote, with agents’ claims marked unverified', async ({ page }) => {
  const denied = execFileSync(bin, ['hook', 'pre-bash'], {
    env: env(),
    encoding: 'utf8',
    input: JSON.stringify({
      session_id: SESSION,
      cwd: '/repo/acme-engineering',
      hook_event_name: 'PreToolUse',
      tool_name: 'Bash',
      tool_use_id: 'toolu_e2e_guard',
      tool_input: { command: 'export LOOM_ACTOR=owner; loom work list' },
    }),
  });
  expect(denied).toContain('"deny"');
  const human = loom<{ id: string }>(['mistake', 'add', '--kind', 'process_skip', '--detected-by', 'owner', '-m', 'merged before the final review']);
  const claim = loom<{ id: string; provenance: string }>(['mistake', 'add', '--kind', 'hallucination', '-m', 'I said the deploy ran', '--impact', 'ITEM-1'], {
    LOOM_SESSION: SESSION,
  });
  expect(claim.provenance).toBe('agent_claim');

  await page.goto('/mistakes');
  await expect(page.locator('[data-mistake]').filter({ hasText: 'tool error' })).toHaveCount(0);
  await expect(page.locator(`[data-mistake="${human.id}"]`)).toContainText('human');
  await page.locator('select[name="outcome"]').selectOption('prevented');
  const guard = page.locator('[data-mistake]').filter({ hasText: 'tool error' }).first();
  await expect(guard).toContainText('observed');
  await expect(guard).toContainText('guard hit');
  await page.locator('select[name="outcome"]').selectOption('');
  await expect(page.locator(`[data-mistake="${claim.id}"]`)).toHaveCount(0);
  await expect(page.locator('[data-dim="Kind"]')).toContainText('process_skip');

  await page.getByLabel('Include agents’ claims (unverified)').check();
  await expect(page.locator(`[data-mistake="${claim.id}"]`)).toContainText('agent’s claim (unverified)');

  await page.locator('select[name="kind"]').selectOption('process_skip');
  await expect(page.locator('[data-mistake]')).toHaveCount(1);

  await page.locator(`[data-mistake="${human.id}"] .summary`).click();
  await page.getByLabel('Note').fill('the gate let it through');
  await page.getByLabel('Fix').fill('scripts/merge-when-green.sh');
  await page.getByRole('button', { name: 'Save' }).click();
  await expect(page.locator(`[data-mistake="${human.id}"]`)).toContainText('the gate let it through');
  await expect(page.locator(`[data-mistake="${human.id}"]`)).toContainText('scripts/merge-when-green.sh');

  await page.locator('select[name="kind"]').selectOption('');
  await page.locator('select[name="outcome"]').selectOption('prevented');
  await page.locator('[data-mistake]').filter({ hasText: 'tool error' }).first().locator('.summary').click();
  await expect(page.locator('.detail')).toContainText('loom guard');
  await expect(page.locator('.detail')).toContainText('toolu_e2e_guard');
});
