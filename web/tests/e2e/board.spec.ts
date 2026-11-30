import { expect, test, type Page } from '@playwright/test';
import { SESSION, loom, seeded, signIn } from './loom';

interface Ev {
  type: string;
  work_id: string | null;
  decision_id: string | null;
  source: string;
  data: Record<string, unknown>;
  to_session: string | null;
}
interface Inbox {
  type: string;
  work_id: string | null;
  decision_id: string | null;
}

const s = seeded();
const card = (page: Page, id: string) => page.locator(`[data-card="${id}"]`);

test.describe.configure({ mode: 'serial' });

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
  await expect(page.getByRole('heading', { name: 'Needs you', exact: true })).toBeVisible();
});

test('a card shows its agents, proofs and priority; the peek panel carries the run tree', async ({ page }) => {
  await page.goto('/board');
  const c = card(page, s.alerts);
  await expect(c).toContainText('waiting on you');
  await expect(c).toContainText('0/2 proofs');
  await expect(c.getByRole('img', { name: 'high priority' })).toBeVisible();
  await expect(c).not.toContainText('risk medium');
  await c.getByRole('button', { name: 'Expiring-certificate alerts' }).click();
  await expect(page).toHaveURL(new RegExp(`peek=${s.alerts}`));
  const detail = page.locator(`[data-peek="${s.alerts}"] [data-detail="${s.alerts}"]`);
  await expect(detail.getByText(`Session ${SESSION.slice(0, 8)}`, { exact: true })).toBeVisible();
  const builder = detail.locator(`[data-run="${s.builder}"]`);
  await expect(builder.getByText('Builder', { exact: true }).first()).toBeVisible();
  await expect(builder.locator(`[data-run="${s.reviewer}"]`).getByText('Reviewer', { exact: true })).toBeVisible();
  const tail = builder.locator(':scope > .detail').getByRole('list', { name: /Last events/ });
  await expect(tail).toContainText(`builder started on ${s.alerts}`);
  await builder.locator(':scope > .row > button').click();
  await expect(tail).toBeHidden();
  await page.keyboard.press('Escape');
  await expect(page.locator('[data-peek]')).toBeHidden();
});

test('a decision is answered inline and routed to the asking session', async ({ page }) => {
  const item = page.locator('.needs').locator(`[data-now="${s.decision}"]`);
  await item.getByRole('button', { name: /^Approve the email/ }).click();
  await expect(item).toBeHidden();
  const d = loom<{ state: string; answer: string; answered_by: string }>(['decide', 'show', s.decision]);
  expect(d).toMatchObject({ state: 'answered', answer: 'Approve', answered_by: 'owner' });
  const inbox = loom<Inbox[]>(['inbox', '--session', SESSION]);
  expect(inbox.filter((i) => i.type === 'decision.answered' && i.decision_id === s.decision)).toHaveLength(1);
});

test('dragging a card persists the move and records work.moved from the board', async ({ page }) => {
  await page.goto('/board');
  const handle = card(page, s.retry).getByLabel(`Drag ${s.retry} to another state`);
  await card(page, s.retry).hover();
  const target = page.locator('[data-column="in_pr"] .zone');
  const from = (await handle.boundingBox())!;
  const to = (await target.boundingBox())!;
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 20, from.y + 10, { steps: 5 });
  await page.mouse.move(to.x + to.width / 2, to.y + 30, { steps: 20 });
  await page.mouse.up();
  await expect(page.locator(`[data-column="in_pr"] [data-card="${s.retry}"]`)).toBeVisible();

  await page.reload();
  await expect(page.locator(`[data-column="in_pr"] [data-card="${s.retry}"]`)).toBeVisible();
  expect(loom<{ work: { state: string } }>(['work', 'show', s.retry]).work.state).toBe('in_review');
  const ev = loom<{ events: Ev[] }>(['work', 'show', s.retry]).events.find((e) => e.type === 'work.moved');
  expect(ev).toMatchObject({ source: 'ui', data: { to: 'in_review' } });
});

test('the description is edited in place as markdown with a sanitised preview, and comments wake the run session', async ({ page }) => {
  await page.addInitScript(() => ((window as unknown as { __xss?: number }).__xss = 0));
  await page.goto(`/work/${s.alerts}`);
  await page.locator(`[data-body="${s.alerts}"]`).click();
  const body = page.getByLabel('Description', { exact: true });
  await body.fill(
    '## Outcome\n**Owners** get an email.\n\n<script>window.__xss = 1</script>\n<img src=x onerror="window.__xss=2">\n[bad](javascript:window.__xss=3)',
  );
  await page.getByRole('tab', { name: 'Preview' }).first().click();
  const preview = page.locator(`[data-preview="body-${s.alerts}"]`);
  await expect(preview.locator('strong')).toHaveText('Owners');
  await expect(preview.locator('script, [onerror], a[href^="javascript"]')).toHaveCount(0);
  await page.getByRole('button', { name: 'Save', exact: true }).click();

  const rendered = page.locator(`[data-body="${s.alerts}"]`);
  await expect(rendered.locator('strong')).toHaveText('Owners');
  await expect(rendered.locator('script, [onerror], a[href^="javascript"]')).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __xss?: number }).__xss)).toBe(0);
  expect(loom<{ work: { body_md: string } }>(['work', 'show', s.alerts]).work.body_md).toContain('**Owners**');

  const box = page.getByLabel('New comment', { exact: true });
  await box.fill('Use the **existing** mail template.');
  await box.press('ControlOrMeta+Enter');
  await expect(page.locator('[data-thread] [data-comment] strong')).toHaveText('existing');
  const inbox = loom<Inbox[]>(['inbox', '--session', SESSION]);
  expect(inbox.some((i) => i.type === 'work.commented' && i.work_id === s.alerts)).toBe(true);
  expect(inbox.some((i) => i.type === 'work.edited' && i.work_id === s.alerts)).toBe(true);
});

test('the title is edited in place and a comment is edited and deleted', async ({ page }) => {
  await page.goto(`/work/${s.docs}`);
  const title = page.getByLabel('Title', { exact: true });
  await expect(title).toHaveValue('Tidy the runbook');
  await title.fill('Tidy the PowerDNS runbook');
  await title.press('Enter');
  await expect.poll(() => loom<{ work: { title: string } }>(['work', 'show', s.docs]).work.title).toBe('Tidy the PowerDNS runbook');

  const box = page.getByLabel('New comment', { exact: true });
  await box.fill('first draft');
  await page.getByRole('button', { name: 'Comment', exact: true }).click();
  const entry = page.locator('[data-thread] [data-comment]', { hasText: 'first draft' });
  await expect(entry).toBeVisible();
  await entry.getByRole('button', { name: 'Edit comment' }).click();
  await page.getByLabel('Edit comment', { exact: true }).fill('second draft');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.locator('[data-thread] [data-comment]', { hasText: 'second draft' })).toContainText('edited');
  await page.locator('[data-thread] [data-comment]', { hasText: 'second draft' }).getByRole('button', { name: 'Delete comment' }).click();
  await page.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect(page.locator('[data-thread] [data-comment]', { hasText: 'second draft' })).toBeHidden();
});

test('the thread filters to comments, GitHub or agents', async ({ page }) => {
  await page.goto(`/work/${s.alerts}`);
  const thread = page.locator('[data-thread]');
  await expect(thread.locator('[data-kind="decision_asked"]').first()).toBeVisible();
  await thread.getByRole('button', { name: /^Comments/ }).click();
  await expect(thread.locator('[data-kind="decision_asked"]')).toHaveCount(0);
  await thread.getByRole('button', { name: /^Agents/ }).click();
  await expect(thread.locator('[data-kind="decision_asked"]').first()).toBeVisible();
  await thread.getByRole('button', { name: /^All/ }).click();
  await expect(thread.locator('[data-kind="created"]')).toHaveCount(1);
});

test('s, p, a and l set status, priority, assignee and labels from the keyboard', async ({ page }) => {
  await page.goto('/board?layout=list');
  await page.locator(`[data-card="${s.retry}"]`).focus();
  await page.keyboard.press('p');
  const menu = page.getByRole('dialog', { name: `Priority for ${s.retry}` });
  await menu.getByRole('combobox').fill('urg');
  await page.keyboard.press('Enter');
  await expect(menu).toBeHidden();
  await expect.poll(() => loom<{ work: { priority: string } }>(['work', 'show', s.retry]).work.priority).toBe('urgent');

  await page.locator(`[data-card="${s.retry}"]`).focus();
  await page.keyboard.press('l');
  const labels = page.getByRole('dialog', { name: `Labels for ${s.retry}` });
  await labels.getByRole('combobox').fill('dns');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Escape');
  await expect.poll(() => loom<{ work: { areas: string[] } }>(['work', 'show', s.retry]).work.areas).toContain('dns');
});

test('List and Board show the same items, B toggles, and a saved view keeps its filters', async ({ page }) => {
  await page.goto('/board');
  await expect(page.locator('[data-column]').first()).toBeVisible();
  const ids = async () => (await page.locator('.main-pane [data-card]').evaluateAll((els) => els.map((e) => e.getAttribute('data-card')))).sort();
  const onBoard = await ids();
  await page.keyboard.press('b');
  await expect(page).toHaveURL(/layout=list/);
  await expect(page.locator('[data-column]')).toHaveCount(0);
  expect(await ids()).toEqual(onBoard);

  await page.getByLabel('Filter by label').selectOption('notifications');
  await page.getByRole('button', { name: 'Save view' }).click();
  await page.getByLabel('View name').fill('Notifications');
  await page.getByLabel('View name').press('Enter');
  const link = page.getByRole('navigation', { name: 'Saved views' }).getByRole('link', { name: 'Notifications' });
  await expect(link).toBeVisible();
  await page.goto('/');
  await link.click();
  await expect(page.locator(`[data-card="${s.alerts}"]`)).toBeVisible();
  await expect(page.locator(`[data-card="${s.retry}"]`)).toBeHidden();
});

test('a fact written by the CLI shows in the activity within a second or two', async ({ page }) => {
  await page.goto('/feed');
  await expect(page.locator('[data-page="feed"] [data-feed]').first()).toBeVisible();
  loom(['evidence', 'add', '--work', s.docs, '--kind', 'manual']);
  await expect(page.locator('[data-page="feed"]')).toContainText(`manual check on ${s.docs}`, { timeout: 2500 });
  loom(['work', 'block', s.docs, '--reason', 'waiting on the SMTP credentials']);
  await page.getByRole('navigation', { name: 'Views' }).getByRole('link', { name: 'Board' }).click();
  await expect(card(page, s.docs).getByText('blocked', { exact: true })).toBeVisible({ timeout: 1000 });
});

test('heartbeat events refetch neither the board nor the feed', async ({ page }) => {
  await page.goto('/feed');
  await expect(page.locator('[data-page="feed"] [data-feed]').first()).toBeVisible();
  const reads: string[] = [];
  page.on('request', (r) => {
    const path = new URL(r.url()).pathname;
    if (path === '/api/board' || path === '/api/feed') reads.push(path);
  });
  for (let i = 0; i < 10; i++) loom(['usage', 'add', '--run', s.builder, '--in', '10', '--out', '5']);
  await page.waitForTimeout(1200);
  expect(reads, 'heartbeats refetched the board or the feed').toHaveLength(0);

  loom(['comment', s.retry, '-m', 'heartbeat check']);
  await expect.poll(() => reads.filter((r) => r === '/api/board').length, { timeout: 1000 }).toBeGreaterThan(0);
});

test('every column fits at 1440 px, and Done widens to older items on request', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const asked: (string | null)[] = [];
  await page.route('**/api/board*', async (route) => {
    const since = new URL(route.request().url()).searchParams.get('done_since');
    asked.push(since);
    const board = await (await route.fetch()).json();
    const template = board.columns.flatMap((c: { cards: unknown[] }) => c.cards)[0];
    const done = (id: string) => ({ ...template, id, title: `Shipped ${id}`, state: 'done', stage: 'qa_verified', released_in: null });
    const col = board.columns.find((c: { state: string }) => c.state === 'done');
    col.cards = since ? [done('CER-90'), done('CER-91'), done('CER-92'), done('CER-93')] : [done('CER-90'), done('CER-91')];
    await route.fulfill({ json: board });
  });
  await page.goto('/board');
  const doneCol = page.locator('[data-column="shipped"]');
  await expect(doneCol.locator('[data-card]')).toHaveCount(2);
  expect(asked.every((a) => a === null), 'the default board asks for no done_since').toBe(true);
  await page.getByRole('button', { name: 'Older' }).click();
  await expect(doneCol.locator('[data-card]')).toHaveCount(4);
  expect(asked.at(-1)).toBe('1970-01-01T00:00:00Z');
  await page.getByRole('button', { name: '14 days' }).click();
  await expect(doneCol.locator('[data-card]')).toHaveCount(2);
});

test('the drawer warns when the item changes under it and refuses the stale save', async ({ page }) => {
  await page.goto(`/work/${s.retry}`);
  await page.getByRole('button', { name: 'Edit details' }).click();
  const dialog = page.getByRole('dialog');
  const title = dialog.getByLabel('Title', { exact: true });
  await expect(title).toHaveValue('DNS retry with backoff');

  loom(['work', 'edit', s.retry, '--title', 'Renamed by an agent']);
  await expect(dialog.getByText('Changed since you opened it')).toBeVisible({ timeout: 2000 });
  await title.fill('Renamed by the owner');
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(page.getByText(`Not saved: ${s.retry} changed since you opened it`)).toBeVisible();
  await expect(dialog).toBeVisible();
  expect(loom<{ work: { title: string } }>(['work', 'show', s.retry]).work.title).toBe('Renamed by an agent');

  await dialog.getByRole('button', { name: 'Keep mine' }).click();
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toBeHidden();
  expect(loom<{ work: { title: string } }>(['work', 'show', s.retry]).work.title).toBe('Renamed by the owner');
});

test('clearing accountable sends null, not an empty string', async ({ page }) => {
  await page.goto(`/work/${s.docs}`);
  await page.getByRole('button', { name: 'Edit details' }).click();
  const dialog = page.getByRole('dialog');
  const accountable = dialog.getByLabel('Accountable', { exact: true });
  await expect(accountable).toHaveValue('owner');
  await accountable.fill('');
  const patch = page.waitForRequest((r) => r.method() === 'PATCH' && r.url().endsWith(`/api/work/${s.docs}`));
  await dialog.getByRole('button', { name: 'Save' }).click();
  expect((await patch).postDataJSON()).toEqual({ accountable_id: null });
});

test('a 401 stops the stream retrying and asks to log in again', async ({ page }) => {
  let streams = 0;
  await page.route('**/api/stream*', (route) => {
    streams++;
    return route.fulfill({ status: 401, json: { error: { code: 'refused', exit: 3, message: 'not signed in' } } });
  });
  await page.reload();
  await expect(page.getByRole('alert').filter({ hasText: 'log in again' })).toBeVisible();
  await page.waitForTimeout(2500);
  expect(streams).toBe(1);
});

test('usage with no sample reads as unknown, not 0%', async ({ page }) => {
  await page.goto('/coord');
  const usage = page.locator('[data-limit="model.weekly"]');
  await expect(usage).toContainText('—');
  await expect(usage).toContainText('unknown');
  await expect(usage).not.toContainText('0%/');
});

test('only the newest feed line is announced to screen readers', async ({ page }) => {
  await page.goto('/feed');
  await expect(page.locator('[data-page="feed"] [data-feed]').first()).toBeVisible();
  await expect(page.locator('[data-page="feed"] [aria-live]')).toHaveCount(1);
  const latest = page.locator('[data-page="feed"] [data-latest]');
  await expect(latest).toHaveAttribute('aria-live', 'polite');
  // CER-308: a review names the head it read.
  loom(['evidence', 'add', '--work', s.retry, '--kind', 'review', '--revision', '3f2a1c9'], { LOOM_NOW: '2026-11-03T12:30:00Z' });
  await expect(latest).toContainText(`review on ${s.retry}`, { timeout: 2500 });
  loom(['usage', 'add', '--run', s.builder, '--in', '1', '--out', '1']);
  await page.waitForTimeout(500);
  await expect(latest).toContainText(`review on ${s.retry}`);
});

test('on a phone, Home leads with Needs you and no page scrolls sideways', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const needs = (await page.getByRole('heading', { name: 'Needs you', exact: true }).boundingBox())!;
  const sessions = (await page.getByRole('heading', { name: 'Sessions', exact: true }).boundingBox())!;
  expect(needs.y).toBeLessThan(sessions.y);
  for (const path of ['/', '/now', '/rules', '/board', '/board?layout=list', `/work/${s.alerts}`, '/my', '/team', '/insights', '/settings']) {
    await page.goto(path);
    await page.waitForTimeout(200);
    expect(await page.evaluate(() => document.documentElement.scrollWidth), path).toBeLessThanOrEqual(390);
  }
});

test('dragging with a filter on keeps the hidden cards in their column', async ({ page }) => {
  await page.goto('/board');
  await page.getByLabel('Filter items').fill('Expiring');
  const target = page.locator('[data-column="in_pr"]');
  await expect(target.locator('[data-card]')).toHaveCount(0);
  await card(page, s.alerts).hover();
  const handle = card(page, s.alerts).getByLabel(`Drag ${s.alerts} to another state`);
  const from = (await handle.boundingBox())!;
  const to = (await target.locator('.zone').boundingBox())!;
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 20, from.y + 10, { steps: 5 });
  await page.mouse.move(to.x + to.width / 2, to.y + 30, { steps: 20 });
  await expect(target.locator('[data-card]')).toHaveCount(1);
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2, { steps: 20 });
  await page.mouse.up();
  await expect(target.locator('[data-card]')).toHaveCount(0);
  await expect(page.locator(`[data-column="building"] [data-card="${s.alerts}"]`)).toBeVisible();
});

test('the quick filters narrow the board', async ({ page }) => {
  await page.goto('/board');
  const bar = page.getByLabel('Filters');
  await bar.getByRole('button', { name: /^Blocked/ }).click();
  await expect(page.locator(`[data-card="${s.docs}"]`)).toBeVisible();
  await expect(page.locator(`[data-card="${s.alerts}"]`)).toBeHidden();
  await bar.getByRole('button', { name: /^Agents running/ }).click();
  await expect(page.locator(`[data-card="${s.alerts}"]`)).toBeVisible();
  await expect(page.locator(`[data-card="${s.docs}"]`)).toBeHidden();
  await bar.getByRole('button', { name: 'Clear' }).click();
  await expect(page.locator(`[data-card="${s.docs}"]`)).toBeVisible();
});

test('the Agents rail lists running agents, puts lost ones first with a resume command, and says when none run', async ({
  page,
}) => {
  await page.goto('/agents');
  const agents = page.locator('.agents');
  const builder = agents.locator(`[data-agent="${s.builder}"]`);
  await expect(builder).toContainText('/builder-1');
  await expect(builder).toContainText(s.alerts);
  await expect(builder).toHaveAttribute('data-state', 'running');
  await expect(agents.locator(`[data-agent="${s.reviewer}"]`)).toContainText('/reviewer-1');

  const probe = loom<{ work: { id: string } }>(['work', 'new', 'Lost run probe', '--repo', 'acme-app', '--type', 'chore']).work.id;
  const lost = loom<{ id: string }>(['run', 'start', '--work', probe, '--kind', 'builder'], { LOOM_NOW: '2026-11-03T11:30:00Z' }).id;
  loom(['run', 'list']);
  const first = agents.locator('li').first();
  await expect(first).toHaveAttribute('data-agent', lost, { timeout: 2000 });
  await expect(first).toHaveAttribute('data-state', 'lost');
  await expect(first.getByRole('button', { name: /Copy the resume command/ })).toBeVisible();

  await page.route('**/api/agents', (route) => route.fulfill({ json: [] }));
  await page.reload();
  await expect(agents).toContainText('No agents running');
});

test('⌘K jumps to work, runs actions and answers decisions', async ({ page }) => {
  const d = loom<{ id: string }>(['decide', 'ask', 'Ship the copy?', 'Yes or no', 'release', '--option', 'Yes', '--option', 'No', '--work', s.retry]);
  await page.reload();
  await page.keyboard.press('ControlOrMeta+k');
  const palette = page.getByRole('dialog', { name: 'Search and commands' });
  const input = palette.getByRole('combobox');
  await expect(input).toBeFocused();

  await input.fill(s.docs);
  await page.keyboard.press('Enter');
  await expect(palette).toBeHidden();
  await expect(page.locator(`[data-peek="${s.docs}"] [data-detail="${s.docs}"]`)).toBeVisible();
  await page.keyboard.press('Escape');

  await page.keyboard.press('ControlOrMeta+k');
  await input.fill(`answer ${d.id} yes`);
  await expect(palette.getByRole('option', { selected: true })).toContainText(`Answer ${d.id}: Yes`);
  await page.keyboard.press('Enter');
  await expect(page.locator(`.needs [data-now="${d.id}"]`)).toBeHidden();
  await expect.poll(() => loom<{ state: string; answer: string }>(['decide', 'show', d.id]).answer).toBe('Yes');

  await page.keyboard.press('ControlOrMeta+k');
  await input.fill('create an item');
  await page.keyboard.press('Enter');
  await expect(page.getByRole('dialog').getByRole('heading', { name: 'New work' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toBeHidden();

  await page.keyboard.press('ControlOrMeta+k');
  await input.fill('zzzz nothing');
  await expect(palette).toContainText('No matches for "zzzz nothing"');
  await page.keyboard.press('Escape');
  await expect(palette).toBeHidden();
});

test('the board is driven from the keyboard', async ({ page }) => {
  await page.goto('/board');
  await page.keyboard.press('j');
  const first = page.locator('[data-card]:focus');
  await expect(first).toHaveCount(1);
  const id = await first.getAttribute('data-card');
  await page.keyboard.press('ArrowRight');
  await expect(page.locator(`[data-card="${id}"]`)).not.toBeFocused();
  await page.keyboard.press('ArrowLeft');
  await expect(page.locator(`[data-card="${id}"]`)).toBeFocused();

  await page.keyboard.press('Enter');
  await expect(page.locator(`[data-peek="${id}"]`)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator(`[data-peek="${id}"]`)).toBeHidden();
  await expect(page.locator(`[data-card="${id}"]`)).toBeFocused();

  await page.keyboard.press('/');
  await expect(page.getByLabel('Filter items')).toBeFocused();
  await page.keyboard.press('Escape');
  await page.keyboard.press('c');
  await expect(page.getByRole('dialog').getByRole('heading', { name: 'New work' })).toBeVisible();
  await page.keyboard.press('Escape');
  await page.keyboard.press('g');
  await page.keyboard.press('i');
  await expect(page).toHaveURL('/insights');
});

test('an id copies to the clipboard', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto(`/work/${s.docs}`);
  await page.getByRole('button', { name: `Copy ${s.docs}` }).click();
  await expect(page.getByText(`Copied ${s.docs}`)).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(s.docs);
});

// CER-645: a finished card says how it ended, never a bare "QA verified"; every card says its newest fact; Home's
// quiet count opens the board on the quiet items.
test('a finished card says how it ended and each card its newest fact', async ({ page }) => {
  const w = loom<{ work: { id: string } }>(['work', 'new', 'Retire the old status page', '--repo', 'acme-app', '--type', 'docs', '--horizon', 'now']).work.id;
  loom(['work', 'move', w, 'done', '--accept', '--reason', 'the page moved to the wiki']);
  await page.goto('/board');
  const c = card(page, w);
  await expect(c.locator('[data-finish]')).toContainText('Done · accepted by hand by');
  await expect(c.locator('[data-finish]')).toContainText('the page moved to the wiki');
  await expect(c).not.toContainText('QA verified');
  await expect(c.locator('[data-carried]')).toHaveText('no PR and no evidence');
  await expect(c.locator('[data-fresh]')).toContainText('Last fact: moved by hand');
  await page.goto('/board?quick=quiet');
  await expect(page.getByRole('button', { name: 'Quiet 3+ days' })).toHaveAttribute('aria-pressed', 'true');
  await expect(card(page, w)).toHaveCount(0);
});
