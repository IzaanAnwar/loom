import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';
import { loom, seeded, signIn } from './loom';

const s = seeded();
const rail = (page: Page) => page.locator('.home');

test.describe.configure({ mode: 'serial' });

test.beforeEach(async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto(signIn());
  await expect(page.getByRole('heading', { name: 'Needs you', exact: true })).toBeVisible();
});

test('an agent row opens its run page; back, forward, reload and Esc all hold', async ({ page }) => {
  await page.goto('/agents');
  await page.locator(`a[href="/runs/${s.builder}"]`).first().click();
  await expect(page).toHaveURL(`/runs/${s.builder}`);
  const run = page.locator('[data-page="run"]');
  await expect(run.getByRole('heading', { level: 1 })).toContainText(`builder-1 on ${s.alerts}`);
  await expect(run).toContainText('item-1-expiry-alerts');
  await expect(run.locator(`[data-child="${s.reviewer}"]`)).toContainText('reviewer-1');
  await expect(run.getByRole('region', { name: 'Timeline' })).toContainText(`builder started on ${s.alerts}`);

  await run.getByRole('button', { name: 'Restart' }).click();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(`loom run resume ${s.builder}`);

  await page.goBack();
  await expect(page).toHaveURL('/agents');
  await page.goForward();
  await expect(run).toBeVisible();
  await page.reload();
  await expect(run.getByRole('heading', { level: 1 })).toContainText(`builder-1 on ${s.alerts}`);

  await run.locator(`[data-child="${s.reviewer}"] a`).click();
  await expect(page).toHaveURL(`/runs/${s.reviewer}`);
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(`/runs/${s.builder}`);
  await run.getByRole('navigation', { name: 'Breadcrumbs' }).getByRole('link', { name: s.alerts }).click();
  await expect(page).toHaveURL(`/work/${s.alerts}`);
});

test('a run opened directly goes back to Agents on Esc', async ({ page }) => {
  await page.goto(`/runs/${s.reviewer}`);
  await expect(page.locator('[data-page="run"] h1')).toContainText('reviewer-1');
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL('/agents');
});

test('the work page carries the item, its runs and its history, and links runs and decisions', async ({ page }) => {
  await page.goto(`/?item=${s.retry}`);
  await expect(page).toHaveURL(`/work/${s.retry}`);
  await page.goto(`/work/${s.alerts}`);
  const work = page.locator('[data-page="work"]');
  await expect(work.getByLabel('Title', { exact: true })).toHaveValue('Expiring-certificate alerts');
  await expect(work.locator(`[data-run="${s.builder}"]`)).toBeVisible();
  await expect(work.getByRole('region', { name: 'Activity' })).toContainText('created the item');

  await work.locator(`[data-run="${s.builder}"] > .row a`).click();
  await expect(page).toHaveURL(`/runs/${s.builder}`);
  await page.goBack();
  await work.getByRole('button', { name: 'Edit details' }).click();
  await expect(page.getByRole('dialog').getByRole('heading', { name: `Edit ${s.alerts}` })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect(page).toHaveURL(`/work/${s.alerts}`);

  await page.goto('/work/ITEM-999');
  await expect(page.locator('[data-page="work"] [role="alert"]')).toContainText('ITEM-999: no work item');
});

test('a decision deep link opens its page, where it is answered inline', async ({ page }) => {
  const d = loom<{ id: string }>(['decide', 'ask', 'Which queue?', 'A or B', 'retries', '--option', 'A', '--option', 'B', '--work', s.retry]);
  await page.goto(`/?item=${d.id}`);
  await expect(page).toHaveURL(`/decisions/${d.id}`);
  const item = page.locator(`[data-page="decision"] [data-decision="${d.id}"]`);
  // LOOM-645: the decision page shows the one ask card: an answer is one click.
  await expect(item.locator(`[data-now="${d.id}"] .headline`)).toBeVisible();
  await item.getByRole('button', { name: 'B', exact: true }).click();
  await expect(item).toContainText('owner:');
  await expect(page.locator('[data-page="decision"]').getByRole('region', { name: 'History' })).toContainText(`answered ${d.id}: B`);
  expect(loom<{ answer: string }>(['decide', 'show', d.id]).answer).toBe('B');
});

test('feed lines open their item, and the feed filters by item', async ({ page }) => {
  loom(['evidence', 'add', '--work', s.docs, '--kind', 'test']);
  await page.goto('/feed');
  const line = page.locator('[data-page="feed"] a.text', { hasText: `test run on ${s.docs}` }).first();
  await line.click();
  await expect(page).toHaveURL(`/work/${s.docs}`);
  await page.goto(`/feed?work=${s.docs}`);
  const lines = page.locator('[data-feed] li');
  await expect(lines.first()).toBeVisible();
  for (const chips of await page.locator('[data-feed] li .chips').allTextContents()) expect(chips).toContain(s.docs);
  await page.getByLabel('Kind').selectOption('evidence');
  await expect(page).toHaveURL(`/feed?work=${s.docs}&kind=evidence`);
  await expect(page.locator('[data-feed] li[data-line^="evidence:"]').first()).toBeVisible();
  await expect(page.locator('[data-feed] li:not([data-line^="evidence:"])')).toHaveCount(0);
  for (const text of await page.locator('[data-feed] li .text').allTextContents()) expect(text).toMatch(new RegExp(`recorded a (passing|failing) .* on ${s.docs}`));
  await page.getByRole('button', { name: /Clear 2 filters/ }).click();
  await expect(page).toHaveURL('/feed');
});

test('a page load reads the feed a page at a time, never the event log', async ({ page }) => {
  const calls: string[] = [];
  page.on('request', (r) => {
    const u = new URL(r.url());
    if (u.pathname.startsWith('/api/')) calls.push(u.pathname + u.search);
  });
  for (const path of ['/', '/feed', '/progress', '/team', '/board']) {
    await page.goto(path);
    await page.waitForTimeout(400);
  }
  expect(calls.filter((c) => c.startsWith('/api/events')), 'no page downloads the event log').toEqual([]);
  expect(calls.filter((c) => c.startsWith('/api/feed')).every((c) => /limit=(15|50)\b/.test(c))).toBe(true);
});

test('a lost run is one line with a Resume button that copies the command', async ({ page }) => {
  const probe = loom<{ work: { id: string } }>(['work', 'new', 'Lost line probe', '--repo', 'acme-app', '--type', 'chore']).work.id;
  const lost = loom<{ id: string }>(['run', 'start', '--work', probe, '--kind', 'builder'], { LOOM_NOW: '2026-11-03T11:00:00Z' }).id;
  loom(['run', 'list']);
  const row = rail(page).locator(`.attention [data-agent="${lost}"]`);
  await expect(row).toHaveAttribute('data-state', 'lost', { timeout: 2000 });
  await expect(row).toContainText('Builder');
  await expect(row).toContainText('Stopped: no reply from it');
  await expect(row).toContainText(probe);
  await expect(row).not.toContainText(lost);
  await row.getByRole('button', { name: /Copy the resume command/ }).click();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(`loom run resume ${lost}`);
  await row.locator('a.main').click();
  await expect(page.locator('[data-ending="lost"]')).toContainText('Lost');
});

test('a run says why it stopped in plain words, with the usage reset time when the event has it', async ({ page }) => {
  await page.route(`**/api/runs/${s.reviewer}`, async (route) => {
    const view = await (await route.fetch()).json();
    view.run.exec_state = 'stalled';
    view.run.end_reason = 'usage_limit';
    view.events.push({
      ...view.events[0], seq: 99999, id: 'E99999', type: 'run.error', ts: '2026-11-03T12:01:00.000Z', outcome: 'fail',
      data: { kind: 'usage_limit', message: 'Claude usage limit reached', resets_at: '2026-11-03T15:00:00.000Z' },
    });
    await route.fulfill({ json: view });
  });
  await page.goto(`/runs/${s.reviewer}`);
  const end = page.locator('[data-ending="stalled"]');
  await expect(end).toContainText('Usage limit, resets');
  await expect(end).toContainText('Claude usage limit reached');
  await expect(page.locator('[data-page="run"]').getByRole('button', { name: 'Restart' })).toHaveClass(/tonal/);
});

test('PR chips open GitHub, and GitHub data says how old it is', async ({ page }) => {
  await page.clock.setFixedTime(new Date('2026-11-03T12:00:40Z'));
  const pr = { url: 'https://github.com/acme/acme-app/pull/612', number: 612, state: 'open', ci: 'success', review: 'approved', review_rounds: 1 };
  let synced = '2026-11-03T12:00:00.000Z';
  await page.route('**/api/board*', async (route) => {
    const board = await (await route.fetch()).json();
    for (const c of board.columns) for (const card of c.cards) if (card.id === s.alerts) card.prs = [pr];
    await route.fulfill({ json: { ...board, gh_synced_at: synced } });
  });
  await page.goto('/board');
  const chip = page.locator(`[data-card="${s.alerts}"] a.pr`);
  await expect(chip).toHaveAttribute('href', pr.url);
  await expect(chip).toHaveAttribute('target', '_blank');
  await page.goto('/team');
  const team = page.locator('.team [data-synced]');
  await expect(team).toContainText('GitHub data 40s old');
  await expect(team).not.toContainText('stale');

  synced = '2026-11-03T11:00:00.000Z';
  await page.reload();
  await expect(team).toContainText('data 1h old');
  await expect(team.getByText('stale')).toBeVisible();
});

test('the Releases page shows each service in prod, what merged since, and the work each release shipped', async ({ page }) => {
  const pr = (number: number, merged_at: string) => ({
    url: `https://github.com/acme/acme-app/pull/${number}`, repo: 'acme/acme-app', number,
    author_id: 'owner', branch: 'item-2-retry', work_id: s.retry, title: `Merged ${number}`, state: 'merged', review: 'approved',
    awaiting: 'none', review_rounds: 1, ci: 'success', checks: [], head_sha: null, merge_sha: 'abc', opened_at: merged_at,
    merged_at, synced_at: '2026-11-03T12:00:00.000Z',
  });
  const service = (key: string, extra: object) => ({
    key, repo: `acme-${key}`, tag: null, release_id: null, recorded_at: null, verified_at: null, before: null, merged_since: {}, ...extra,
  });
  await page.route('**/api/releases', (route) =>
    route.fulfill({
      json: {
        at: '2026-11-03T12:00:00.000Z',
        synced_at: '2026-11-03T12:00:00.000Z',
        services: [
          service('app', {
            tag: 'rel-v0.3.16', release_id: 'REL-2', recorded_at: '2026-11-02T12:00:00.000Z', before: 'rel-v0.3.15',
            merged_since: {
              release: [pr(641, '2026-11-03T10:00:00.000Z'), pr(640, '2026-11-03T09:00:00.000Z')],
              'patch-release': [pr(650, '2026-11-03T11:00:00.000Z')],
            },
          }),
          service('cm', { tag: 'rel-v0.1.17', release_id: 'REL-2', recorded_at: '2026-11-02T12:00:00.000Z', verified_at: '2026-11-02T13:00:00.000Z' }),
          service('rdap', {}),
        ],
        releases: [
          { id: 'REL-2', tags: { app: 'rel-v0.3.16', cm: 'rel-v0.1.17' }, recorded_at: '2026-11-02T12:00:00.000Z', verified_at: null, work_ids: [s.alerts], work: [{ id: s.alerts, title: 'Expiring-certificate alerts', state: 'in_progress' }], detected: true, checked: false, checks_missing: false },
          { id: 'REL-1', tags: { app: 'rel-v0.3.15' }, recorded_at: '2026-10-29T12:00:00.000Z', verified_at: null, work_ids: [], work: [], detected: false, checked: false, checks_missing: true },
        ],
        leases: [],
      },
    }),
  );
  await page.goto('/releases');
  const app = page.locator('[data-service="app"]');
  await expect(app).toContainText('rel-v0.3.16');
  await expect(app).toContainText('not verified');
  await expect(app).toContainText('rel-v0.3.15');
  await expect(app.locator('[data-col="release"]')).toHaveText('2 PRs');
  await expect(app.locator('[data-col="patch-release"]')).toHaveText('1 PR');
  await expect(app.locator('[data-col="other"]')).toHaveText('—');
  await expect(page.locator('[data-service="cm"] .chip')).toHaveText('verified');
  await expect(page.locator('[data-service="rdap"]')).toContainText('no release recorded');
  const merged = page.locator('[data-merged="app"]');
  await expect(merged.locator('[data-branch="release"]')).toHaveText('On release 2');
  await expect(merged.locator('[data-branch-list="release"] li')).toHaveText([/#641/, /#640/]);
  await expect(merged.locator('[data-branch-list="patch-release"]')).toContainText('acme-app#650');
  await expect(merged.locator('h4').first()).toHaveText('On release 2');
  await page.locator('[data-release="REL-2"]').getByRole('link', { name: new RegExp(s.alerts) }).click();
  await expect(page).toHaveURL(`/work/${s.alerts}`);
  await page.goBack();
  await expect(page.locator('[data-release="REL-1"]')).toContainText('No work items linked');
  await expect(page.locator('[data-release="REL-1"]')).toContainText('prod checks missing');
  await expect(page.locator('[data-release="REL-2"] header')).toContainText('detected');
  await expect(page.locator('[data-unverified]')).toContainText('1 of 2 releases have no prod checks');
});

test('the real Releases API answers with every configured service', async ({ page }) => {
  const res = await page.request.get('/api/releases');
  expect(res.status()).toBe(200);
  const body = await res.json();
  expect(body.services.map((x: { key: string }) => x.key)).toContain('app');
  expect(body.releases).toEqual([]);
});

test('the release train shows the tag order, each service verdict and every item proof', async ({ page }) => {
  const fixture = JSON.parse(readFileSync(new URL('../../../loom/fixtures/cli/train.json', import.meta.url), 'utf8'));
  await page.route('**/api/train', (route) => route.fulfill({ json: fixture }));
  await page.getByRole('link', { name: 'Shipping' }).click();
  await expect(page).toHaveURL('/train');
  await expect(page.locator('[data-order]')).toContainText('Tag in this order');
  await expect(page.locator('.order .step')).toHaveText(['domains', 'app']);
  const app = page.locator('[data-service="app"]');
  await expect(app.locator('[data-verdict]')).toHaveText(/Ready after\s+domains/);
  await expect(app.locator('[data-item] [data-cell="rollout"] .mark')).toHaveAttribute('aria-label', 'Rollout order: missing');
  await expect(page.locator('[data-service="domains"] [data-verdict]')).toHaveText('Ready to tag');
  await expect(page.locator('.idle')).toContainText('agent');
  await app.locator('[data-item] a').first().click();
  await expect(page).toHaveURL(/\/work\/ITEM-2/);
});

test('the real train API answers and an item page carries its proof matrix', async ({ page }) => {
  const res = await page.request.get('/api/train');
  expect(res.status()).toBe(200);
  expect((await res.json()).services.map((x: { key: string }) => x.key)).toContain('app');
  await page.goto(`/work/${s.alerts}`);
  const work = await (await page.request.get(`/api/work/${s.alerts}`)).json();
  expect(work.matrix.cells.map((c: { key: string }) => c.key)).toEqual(['review', 'ci', 'qa_deploy', 'qa_verified', 'deploy_audit', 'rollout']);
});
