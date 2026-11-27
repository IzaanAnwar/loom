import { expect, test } from '@playwright/test';
import { SESSION, loom, seeded, signIn } from './loom';

const s = seeded();

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
  await expect(page.getByRole('heading', { name: 'Needs you', exact: true })).toBeVisible();
});

test('home answers needs you, then what needs attention, then the sessions, then the week', async ({ page }) => {
  const order = await Promise.all(
    ['Needs you', 'Needs attention', 'Sessions', 'Today'].map(async (name) => (await page.getByRole('heading', { name, exact: true }).boundingBox())!.y),
  );
  expect([...order].sort((a, b) => a - b)).toEqual(order);
  const d = loom<{ id: string }>(['decide', 'ask', 'Pick the digest day', 'Monday or Friday?', `${s.retry} build`, '--situation', 'The weekly digest has no day yet',
    '--option', 'Monday', '--does', 'the digest goes out at the start of the week', '--work', s.retry], { LOOM_SESSION: SESSION }).id;
  const card = page.locator(`.needs [data-now="${d}"]`);
  await expect(card).toContainText('Monday or Friday?');
  await expect(page.locator('.sessions')).toContainText('Waiting on you');
  await expect(page.locator('[data-machine]')).toContainText('Machine');
  await card.getByRole('button', { name: /^Monday/ }).click();
  await expect(card).toHaveCount(0);
  expect(loom<{ answer: string }>(['decide', 'show', d]).answer).toBe('Monday');
  await page.goto('/board');
  await expect(page.locator(`[data-card="${s.alerts}"] [role="progressbar"]`)).toHaveAttribute('aria-valuemax', '2');
});

test('a failing sync shows a strip with the error and the last success', async ({ page }) => {
  await page.route('**/api/home', async (route) => {
    const home = await (await route.fetch()).json();
    home.sync = { ...home.sync, ok_at: '2026-11-03T11:00:00.000Z', error: 'gh api graphql failed: HTTP 502', error_at: '2026-11-03T11:58:00.000Z' };
    await route.fulfill({ json: home });
  });
  await page.reload();
  const strip = page.getByRole('alert').filter({ hasText: 'GitHub sync is failing' });
  await expect(strip).toContainText('HTTP 502');
  await expect(strip).toContainText('Last success');
});

test('the board filters by repo, person, session and label', async ({ page }) => {
  await page.goto('/board');
  await page.getByLabel('Filter by label').selectOption('notifications');
  await expect(page.locator(`[data-card="${s.alerts}"]`)).toBeVisible();
  await expect(page.locator(`[data-card="${s.retry}"]`)).toBeHidden();
  await page.getByRole('button', { name: 'Clear', exact: true }).click();
  await expect(page.locator(`[data-card="${s.retry}"]`)).toBeVisible();
});

test('the work page shows the lineage from merge to prod', async ({ page }) => {
  await page.route(`**/api/work/${s.alerts}`, async (route) => {
    const view = await (await route.fetch()).json();
    const pr = {
      url: 'https://github.com/acme/acme-app/pull/9', repo: 'acme/acme-app', number: 9, author_id: 'owner',
      branch: 'cer-1-alerts', base: 'release', work_id: s.alerts, title: 'Alerts', state: 'merged', review: 'approved', awaiting: 'none',
      review_rounds: 1, ci: 'success', checks: [{ name: 'build', status: 'completed', conclusion: 'success', started_at: null, completed_at: null, url: 'https://github.com/x' }],
      head_sha: 'h', merge_sha: '3f9a2c1d00', opened_at: '2026-11-03T10:00:00.000Z', merged_at: '2026-11-03T11:00:00.000Z', synced_at: '2026-11-03T11:59:00.000Z',
      detail: { reviews: [{ login: 'CyOtherLogin', state: 'approved', at: '2026-11-03T10:30:00.000Z' }], requested: [], mergeable: null, merge_state: null, updated_at: null, issues: [], author_login: 'owner-login' },
    };
    view.lineage = {
      issues: [{ ref: 'acme/acme-app#12', url: 'https://github.com/acme/acme-app/issues/12', issue: null, link: null }],
      prs: [{ pr, owner: null, deploys: [{ id: 'CS_1', repo: pr.repo, sha: '3f9a2c1d00', workflow: 'Build and Deploy', event: 'push', branch: 'release', status: 'completed', conclusion: 'success', url: 'https://github.com/runs/1', created_at: null, updated_at: null, synced_at: pr.synced_at }],
        tags: { repo: pr.repo, sha: '3f9a2c1d00', tags: ['rel-v0.3.26'], checked_at: pr.synced_at }, prod: { service: 'app', tag: 'rel-v0.3.26', in_prod: true } }],
      stages: { prs_merged: 1, prs_total: 1, qa_deployed: true, qa_verified: false, done: false, released_in: null },
      owner: null, synced_at: '2026-11-03T11:59:00.000Z', sync_failing: false,
    };
    await route.fulfill({ json: view });
  });
  await page.goto(`/work/${s.alerts}`);
  const lin = page.locator(`[data-lineage="${s.alerts}"]`);
  await expect(lin).toContainText('Merged 1/1');
  await expect(lin).toContainText('QA deploy passed');
  await expect(lin).toContainText('CyOtherLogin: approved');
  await expect(lin.getByRole('link', { name: 'Build and Deploy' })).toHaveAttribute('href', 'https://github.com/runs/1');
  await expect(lin).toContainText('app prod: rel-v0.3.26 · in prod');
  await expect(lin).toContainText('acme/acme-app#12');
});

test('full access shows on the machine strip, and an agent answer under it says so', async ({ page }) => {
  loom(['grant', 'full-access', '--until', '2026-11-04T12:00:00Z']);
  try {
    await page.reload();
    const strip = page.locator('[data-access="full"]');
    await expect(strip).toContainText('Agents: full access since');
    await expect(strip).toContainText('by owner');
    const gate = loom<{ id: string }>(['decide', 'ask', 'Merge gate probe', 'Approve?', 'the merge', '--gate', 'merge', '--work', s.retry]).id;
    loom(['decide', 'answer', gate, 'Approve'], { CLAUDECODE: '1' });
    await page.goto(`/decisions/${gate}`);
    await expect(page.locator('.answer')).toContainText('agent:main (full access):');
  } finally {
    loom(['grant', 'revoke']);
  }
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Needs you', exact: true })).toBeVisible();
  await expect(page.locator('[data-access="full"]')).toHaveCount(0);
});

test('a gate waiting on review is a quiet count on Needs you, and the owner can still answer it early', async ({ page }) => {
  const pr = 'https://github.com/acme/acme-app/pull/9301';
  const gate = loom<{ id: string; stage: string }>(
    ['decide', 'ask', 'Merge gate: acme-app#9301 changes billing paths', 'Approve the billing change', `${s.retry} merge (${pr})`,
      '--kind', 'approval', '--gate', 'merge', '--option', 'Approve', '--work', s.retry],
    { LOOM_ACTOR: 'service:gh' },
  );
  expect(gate.stage).toBe('awaiting_review');
  await page.reload();
  const needs = page.locator('.needs');
  await expect(needs.locator('[data-waiting-review]')).toHaveText('1 approval waiting on review');
  await expect(needs.locator(`[data-now="${gate.id}"]`)).toHaveCount(0);

  await page.goto(`/decisions/${gate.id}`);
  const item = page.locator(`[data-decision="${gate.id}"]`);
  await expect(item).toContainText('Waiting on review');
  await item.getByRole('button', { name: 'Approve' }).click();
  await item.getByRole('button', { name: 'Send answer' }).click();
  await expect(item.locator('.answer')).toContainText('Approve');
  await page.goto('/');
  await expect(page.locator('.needs [data-waiting-review]')).toHaveCount(0);
});

test('the Now page answers a question in one tap, and the away switch is the owner\'s', async ({ page }) => {
  const d = loom<{ id: string }>(['decide', 'ask', 'Clean the Go cache?', 'Free disk is 9 GB. Clean it?', 'the heavy run waits for 10 GB',
    '--situation', 'The Go module cache holds 4 GB a rebuild downloads again',
    '--option', 'Clean it', '--does', 'frees 4 GB now', '--option', 'Leave it', '--does', 'the heavy run keeps waiting', '--work', s.retry], { LOOM_SESSION: SESSION }).id;
  await page.goto('/now');
  // CER-579: the queue row opens the ask in full beside it.
  await page.locator(`[data-row="${d}"]`).click();
  const card = page.locator(`[data-now="${d}"]`);
  await expect(card).toContainText('Free disk is 9 GB. Clean it?');
  // CER-306: the context comes first, then the options with what each does.
  await expect(card.locator('[data-part="situation"]')).toContainText('The Go module cache holds 4 GB');
  // CER-579: what it blocks shows once, on its queue row; the card leaves out a "why" that only repeats it.
  await expect(page.locator(`[data-row="${d}"]`)).toContainText('blocks the heavy run waits for 10 GB');
  await expect(card.getByRole('button', { name: /Leave it/ })).toContainText('the heavy run keeps waiting');
  await page.getByRole('button', { name: "I'm away" }).click();
  await expect(page.getByRole('button', { name: 'Away: questions come here first' })).toBeVisible();
  expect(loom<{ away: boolean }>(['now']).away).toBe(true);
  await page.getByRole('button', { name: 'Away: questions come here first' }).click();
  await card.getByRole('button', { name: /^Leave it/ }).click();
  await expect(card).toHaveCount(0);
  expect(loom<{ answer: string }>(['decide', 'show', d]).answer).toBe('Leave it');
});

test('rules: an agent proposes, the owner confirms on the Rules page', async ({ page }) => {
  const r = loom<{ id: string; status: string }>(['rule', 'add', 'Merge reviewed, green loom PRs without asking', '--source', 'again its your tool so decide', '--scope', 'loom'], { LOOM_SESSION: SESSION });
  expect(r.status).toBe('proposed');
  await page.goto('/rules');
  await expect(page.getByText('Merge reviewed, green loom PRs without asking')).toBeVisible();
  await page.getByRole('button', { name: 'Confirm' }).first().click();
  await expect(page.locator('.rule.proposed')).toHaveCount(0);
  expect(loom<{ id: string; status: string }[]>(['rule', 'list']).find((x) => x.id === r.id)?.status).toBe('active');
});
