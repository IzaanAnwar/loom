import { expect, test, type Page } from '@playwright/test';
import fixture from '../../src/lib/hub-fixture.json' with { type: 'json' };
import * as demo from './demo';

/** The hub pages on the demo team. SCREENS=<dir> also saves a screenshot of each page for design review. */
const SCREENS = process.env.SCREENS;

/** Markdown as the server's renderer would send it, for the mocked /api/render: bold and paragraphs only. */
const inline = (t: string) => t.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
const html = (md: string) =>
  md
    .split(/\n\n+/)
    .map((p) => (/^- /.test(p) ? `<ul>${p.split(/\n/).map((l) => `<li>${inline(l.replace(/^- /, ''))}</li>`).join('')}</ul>` : `<p>${inline(p)}</p>`))
    .join('');

async function mock(page: Page, writes: { method: string; path: string; body: unknown }[] = []) {
  await page.clock.setFixedTime(new Date('2026-12-01T10:00:00Z'));
  await page.route('**/api/render', (route) =>
    route.fulfill({ json: (route.request().postDataJSON() as { items: { text: string }[] }).items.map((i) => ({ html: html(i.text) })) }),
  );
  await page.route('**/api/preview', (route) => route.fulfill({ json: { html: html((route.request().postDataJSON() as { body_md: string }).body_md) } }));
  await page.route('**/hub/api/**', async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.replace('/hub/api/', '');
    if (path === 'charts') return route.fulfill({ json: fixture.charts });
    const id = path.startsWith('outcomes/') ? path.split('/')[1] : 'TEAM-12';
    if (req.method() !== 'GET') {
      writes.push({ method: req.method(), path, body: req.postDataJSON() });
      const made = { ...(demo.board.cards.find((c) => c.id === id) ?? demo.board.cards[0]), id, title: 'Made', modules: [], parent: null };
      if (path.endsWith('/split')) return route.fulfill({ json: [made] });
      // Comment and link writes answer with the card's story, other card writes with the card as it stands.
      if (/\/(comments|links)(\/|$)/.test(path)) return route.fulfill({ json: demo.story(id) });
      return route.fulfill({ json: demo.board.cards.find((c) => c.id === id) ?? made });
    }
    if (/^outcomes\/[^/]+\/story$/.test(path)) {
      const st = demo.story(id);
      return st ? route.fulfill({ json: st }) : route.fulfill({ status: 400, json: { error: { message: `no card ${id}` } } });
    }
    const data: Record<string, unknown> = {
      me: demo.me,
      cards: demo.board,
      overview: demo.overview,
      people: demo.people,
      tokens: demo.tokens,
      sealed: demo.sealed,
      report: demo.report,
    };
    return path in data ? route.fulfill({ json: data[path] }) : route.fulfill({ status: 404, json: { error: { message: 'not found' } } });
  });
}

async function shot(page: Page, name: string) {
  if (SCREENS) await page.screenshot({ path: `${SCREENS}/${name}.png` });
}

test('overview answers on one screen', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#overview');
  const main = page.locator('.main-pane');
  for (const text of ['Invoice PDF footer', 'Reminder email templates', 'Send the 1-day reminder by SMS too?', 'mail provider raising the send limit', 'acme-app', '$39.20']) {
    await expect(main.getByText(text).first()).toBeVisible();
  }
  await expect(main.locator('[data-features]').getByText('Renewals reminders')).toBeVisible();
  await shot(page, 'overview');
});

test('board: six fact columns, modules on feature cards, swimlanes, list, filters, panel', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#board');
  for (const col of ['Shaping', 'Building', 'Waiting', 'On QA', 'Verified', 'Shipped']) await expect(page.locator('.colhead', { hasText: col })).toBeVisible();
  const feature = page.locator('[data-card="TEAM-4"]');
  await expect(feature.getByRole('list', { name: 'Modules' }).getByRole('listitem')).toHaveCount(2);
  await expect(page.locator('[data-column="waiting"] [data-card="TEAM-6"]')).toBeVisible();
  await expect(page.locator('.colhead', { hasText: 'Shipped' })).toBeInViewport();
  await shot(page, 'board-kanban');
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.waitForTimeout(300);
  await shot(page, 'board-kanban-dark');
  await page.emulateMedia({ colorScheme: 'light' });

  await page.getByLabel('Swimlanes').selectOption('person');
  await expect(page.locator('.lane', { hasText: 'Ana' })).toBeVisible();
  await shot(page, 'board-swimlanes');
  await page.getByLabel('Swimlanes').selectOption('none');

  await page.getByLabel('Filter by person').selectOption('bo');
  await expect(page.locator('[data-card]')).toHaveCount(2);
  // A set filter shows as its field and value, removable; an empty column says what it has none of.
  await expect(page.getByRole('button', { name: 'Remove the filter Person: Bo' })).toBeVisible();
  await expect(page.locator('.empty', { hasText: 'No cards for Bo in Shaping' })).toBeVisible();
  await page.locator('.filterbar').getByRole('button', { name: 'Clear filters' }).click();

  await page.getByRole('button', { name: 'List' }).click();
  await expect(page.getByRole('listitem').filter({ hasText: 'Two-factor sign-in' })).toBeVisible();
  await shot(page, 'board-list');
  await page.getByRole('button', { name: 'Board' }).click();

  await page.locator('[data-card="TEAM-6"] .title').click();
  const panel = page.locator('[data-hub-panel="TEAM-6"]');
  for (const text of ['Parts', 'Likely done', 'Waiting on', 'Pull requests', 'History', 'Few finished items']) await expect(panel.getByText(text).first()).toBeVisible();
  await expect(panel.getByText('#12')).toBeVisible();
  await page.waitForTimeout(400);
  await shot(page, 'card-panel');
  await page.keyboard.press('Escape');
  await expect(panel).toBeHidden();

  await page.locator('[data-card="TEAM-10"]').first().focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('[data-hub-panel="TEAM-10"]')).toBeVisible();
});

test('create a feature, split it into modules and assign each', async ({ page }) => {
  const writes: { method: string; path: string; body: unknown }[] = [];
  await mock(page, writes);
  await page.goto('/hub/#board');
  await page.getByRole('button', { name: 'New feature' }).click();
  const dialog = page.getByRole('dialog', { name: 'New feature' });
  await dialog.getByRole('textbox', { name: 'Feature name' }).fill('Saved searches');
  await dialog.getByLabel('Owner').selectOption('ana');
  await page.getByRole('button', { name: 'Add a module' }).click();
  await page.getByLabel('Module 1', { exact: true }).fill('Search API');
  await page.getByLabel('Module 1 person').selectOption('bo');
  await page.getByRole('button', { name: 'Add a module' }).click();
  await page.getByLabel('Module 2', { exact: true }).fill('Search page');
  await page.getByLabel('Module 2 person').selectOption('dee');
  await shot(page, 'new-feature');
  await page.getByRole('button', { name: 'Create feature' }).click();
  await expect.poll(() => writes.length).toBe(2);
  expect(writes[0]).toMatchObject({ method: 'POST', path: 'outcomes', body: { title: 'Saved searches', assignee: 'ana' } });
  expect(writes[1]).toMatchObject({
    path: 'outcomes/TEAM-12/split',
    body: { modules: [{ title: 'Search API', assignee: 'bo' }, { title: 'Search page', assignee: 'dee' }] },
  });
});

test('card panel: description, labels, size, Jira, links, comments and a history by day', async ({ page }) => {
  const writes: { method: string; path: string; body: unknown }[] = [];
  await mock(page, writes);
  await page.goto('/hub/#board/TEAM-4');
  const panel = page.locator('[data-hub-panel="TEAM-4"]');
  await expect(panel).toBeVisible();
  await expect(panel.locator('.desc strong', { hasText: '30, 7 and 1 day' })).toBeVisible();
  for (const text of ['billing', 'Linked cards', 'Relates to', 'Two-factor sign-in', 'Comments', 'new template', 'Today', 'Yesterday', '0 of 4 done']) {
    await expect(panel.getByText(text, { exact: false }).first()).toBeVisible();
  }
  await expect(panel.getByRole('link', { name: /ACME-41/ })).toHaveAttribute('href', 'https://acme.atlassian.net/browse/ACME-41');
  await expect(panel.getByLabel('Size')).toHaveValue('l');
  // The board's card carries its newest 10 lines and a comment count; the panel reads the whole story.
  expect(demo.board.cards.find((c) => c.id === 'TEAM-4')!.history.length).toBe(10);
  // Every line reads who (bold) and what they did, people by name.
  await expect(panel.locator('li[data-kind="created"]')).toContainText('Lead created this card and assigned it to Ana');
  // A PR line names whose laptop saw it as the one who reported it (not as the one who did it).
  const pr = panel.locator('li[data-kind="pr"]').first();
  await expect(pr).toContainText('opened PR acme-app#88');
  await expect(pr.locator('b')).toHaveText("Ana's laptop");
  // Only its author edits or deletes a comment (the demo's person is lead).
  await expect(panel.locator('[data-comment="CC-2"]').getByRole('button', { name: 'Edit' })).toBeVisible();
  await expect(panel.locator('[data-comment="CC-1"]').getByRole('button', { name: 'Edit' })).toHaveCount(0);
  await page.waitForTimeout(400);
  await shot(page, 'card-panel-story');
  await panel.locator('.body').evaluate((el) => el.scrollTo(0, el.scrollHeight));
  await shot(page, 'card-panel-story-history');
  await page.emulateMedia({ colorScheme: 'dark' });
  await panel.locator('.body').evaluate((el) => el.scrollTo(0, 0));
  await page.waitForTimeout(300);
  await shot(page, 'card-panel-story-dark');
  await page.emulateMedia({ colorScheme: 'light' });

  // CI results and reviews fold into one line; opened, a module's facts name the module.
  await panel.getByRole('button', { name: /reported 4 CI and review events/ }).click();
  await expect(panel.getByText('reported review round 2 on acme-api#14 in Reminder schedule and send job')).toBeVisible();

  await panel.getByRole('button', { name: 'Edit description' }).click();
  await panel.getByRole('textbox', { name: 'Description' }).fill('New **words**');
  await panel.getByRole('button', { name: 'Save', exact: true }).click();
  await panel.getByRole('button', { name: 'Add label', exact: true }).click();
  await panel.getByLabel('New label').fill('Urgent fix');
  await panel.getByLabel('New label').press('Enter');
  await panel.getByLabel('Size').selectOption('xl');
  // Unlinking needs no confirm: it says what happened and offers Undo.
  await panel.getByRole('button', { name: 'Jira story actions' }).click();
  await panel.getByRole('menuitem', { name: 'Unlink' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'Unlinked ACME-41 from TEAM-4' })).toBeVisible();
  await page.getByRole('button', { name: 'Undo' }).click();
  // An empty comment isn't sent: the box takes focus and says so.
  await panel.getByRole('button', { name: 'Comment', exact: true }).click();
  await expect(panel.getByText('Write a comment first')).toBeVisible();
  await expect(panel.getByRole('textbox', { name: 'New comment' })).toBeFocused();
  await panel.getByRole('textbox', { name: 'New comment' }).fill('Looks good');
  await panel.getByRole('button', { name: 'Comment', exact: true }).click();
  await panel.getByRole('button', { name: 'Link a card' }).click();
  await panel.getByLabel('Link kind').selectOption('blocked_by');
  await panel.getByLabel('Card to link').selectOption('TEAM-11');
  await panel.getByRole('button', { name: 'Link', exact: true }).click();
  // A new owner shows on the overview and the people page too: the board is read again.
  let reads = 0;
  page.on('request', (r) => r.method() === 'GET' && r.url().endsWith('/hub/api/cards') && reads++);
  await panel.getByLabel('Owner').selectOption('bo');
  await expect.poll(() => reads).toBeGreaterThan(0);
  await expect.poll(() => writes.length).toBe(8);
  expect(writes).toEqual([
    { method: 'PATCH', path: 'outcomes/TEAM-4', body: { description: 'New **words**' } },
    { method: 'PATCH', path: 'outcomes/TEAM-4', body: { labels: ['billing', 'email', 'Urgent fix'] } },
    { method: 'PATCH', path: 'outcomes/TEAM-4', body: { estimate: 'xl' } },
    { method: 'PATCH', path: 'outcomes/TEAM-4', body: { jira_key: null, expect_jira_key: 'ACME-41' } },
    { method: 'PATCH', path: 'outcomes/TEAM-4', body: { jira_key: 'ACME-41', expect_jira_key: null } },
    { method: 'POST', path: 'outcomes/TEAM-4/comments', body: { body: 'Looks good' } },
    { method: 'POST', path: 'outcomes/TEAM-4/links', body: { kind: 'blocked_by', card: 'TEAM-11' } },
    { method: 'POST', path: 'outcomes/TEAM-4/assign', body: { assignee: 'bo' } },
  ]);
});

test('the target date opens a popover and saves once, a whole date from 2000 on', async ({ page }) => {
  const writes: { method: string; path: string; body: unknown }[] = [];
  await mock(page, writes);
  await page.goto('/hub/#board/TEAM-4');
  const panel = page.locator('[data-hub-panel="TEAM-4"]');
  const trigger = panel.getByRole('button', { name: 'Target date' });
  await expect(trigger).toHaveText('Dec 12');
  // No native date field until the popover opens; Esc closes it without saving, and the panel stays.
  await expect(panel.locator('input[type="date"]')).toHaveCount(0);
  await trigger.click();
  const pop = panel.getByRole('dialog', { name: 'Target date' });
  await pop.getByLabel('Target date').fill('0002-12-12');
  await pop.getByRole('button', { name: 'Done' }).click();
  await expect(pop.getByRole('alert')).toHaveText('Pick a whole date from the year 2000 on');
  await page.keyboard.press('Escape');
  await expect(pop).toHaveCount(0);
  await expect(panel).toBeVisible();
  // Done on the same date writes nothing; a new date writes once.
  await trigger.click();
  await pop.getByRole('button', { name: 'Done' }).click();
  await trigger.click();
  await pop.getByLabel('Target date').fill('2026-12-19');
  await pop.getByRole('button', { name: 'Done' }).click();
  await expect.poll(() => writes.length).toBe(1);
  await page.waitForTimeout(200);
  expect(writes).toEqual([{ method: 'PATCH', path: 'outcomes/TEAM-4', body: { target_date: '2026-12-19' } }]);
  // Every field's chevron sits in one column.
  const right = async (name: string) => {
    const b = (await panel.getByLabel(name, { exact: true }).first().boundingBox())!;
    return Math.round(b.x + b.width);
  };
  const edges = await Promise.all(['Owner', 'Priority', 'Size'].map(right));
  const t = (await trigger.boundingBox())!;
  expect(new Set([...edges, Math.round(t.x + t.width)]).size).toBe(1);
});

test('a removed label or card link comes back with Undo', async ({ page }) => {
  const writes: { method: string; path: string; body: unknown }[] = [];
  await mock(page, writes);
  await page.goto('/hub/#board/TEAM-4');
  const panel = page.locator('[data-hub-panel="TEAM-4"]');
  await panel.getByRole('button', { name: 'Remove label billing' }).click();
  await page.getByRole('button', { name: 'Undo' }).click();
  await panel.getByRole('button', { name: 'Remove the link to TEAM-3' }).click();
  await page.getByRole('button', { name: 'Undo' }).click();
  await expect.poll(() => writes.length).toBe(4);
  expect(writes[0]).toMatchObject({ method: 'PATCH', body: { labels: ['email'] } });
  expect(writes[1]).toMatchObject({ method: 'PATCH', body: { labels: expect.arrayContaining(['billing', 'email']) } });
  expect(writes[2]).toMatchObject({ method: 'DELETE', path: 'outcomes/TEAM-4/links/TEAM-3' });
  expect(writes[3]).toMatchObject({ method: 'POST', path: 'outcomes/TEAM-4/links', body: { kind: 'relates', card: 'TEAM-3' } });
});

test('a card with no Jira story links a key or asks for one', async ({ page }) => {
  const writes: { method: string; path: string; body: unknown }[] = [];
  await mock(page, writes);
  await page.goto('/hub/#board/TEAM-11');
  const panel = page.locator('[data-hub-panel="TEAM-11"]');
  await expect(panel.getByText('Not linked')).toBeVisible();
  await panel.getByRole('button', { name: 'Link Jira key' }).click();
  await panel.getByLabel('Jira key').fill('acme-77');
  await panel.getByRole('button', { name: 'Link', exact: true }).click();
  await expect.poll(() => writes.length).toBe(1);
  await page.goto('/hub/#board/TEAM-11');
  await panel.getByRole('button', { name: 'Create Jira story' }).click();
  await expect.poll(() => writes.length).toBe(2);
  expect(writes).toEqual([
    { method: 'PATCH', path: 'outcomes/TEAM-11', body: { jira_key: 'ACME-77' } },
    { method: 'PATCH', path: 'outcomes/TEAM-11', body: { jira_story: true } },
  ]);
});

test('board: labels filter, a blocked card says so', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#board');
  const blocked = page.locator('[data-card="TEAM-6"]');
  await expect(blocked.getByText('Blocked by TEAM-5')).toBeVisible();
  await expect(page.locator('[data-card="TEAM-3"]').getByText('security')).toBeVisible();
  await page.getByLabel('Filter by label').selectOption('email');
  await expect(page.locator('[data-card]')).toHaveCount(3);
  await expect(page.locator('.fchip', { hasText: 'Label: email' })).toBeVisible();
  await expect(page.locator('.empty', { hasText: 'No email cards in Shaping' }).getByRole('button', { name: 'Clear filters' })).toBeVisible();
  await page.waitForTimeout(300);
  await shot(page, 'board-labels-blocked');
  await page.getByRole('button', { name: 'List' }).click();
  await expect(page.getByRole('listitem').filter({ hasText: 'Reminder email templates' }).getByText('Blocked')).toBeVisible();
  await page.getByRole('button', { name: 'Board' }).click();
});

test('split with one Jira story per module', async ({ page }) => {
  const writes: { method: string; path: string; body: unknown }[] = [];
  await mock(page, writes);
  await page.goto('/hub/#board/TEAM-7');
  await page.getByRole('button', { name: 'Split into modules' }).click();
  const dialog = page.getByRole('dialog', { name: 'Split TEAM-7 into modules' });
  await dialog.getByLabel('Module 1', { exact: true }).fill('Invite emails');
  await dialog.getByLabel('Module 1 person').selectOption('bo');
  // Jira is optional: the box starts unticked, and the button says what it makes.
  const stories = dialog.getByRole('checkbox', { name: /Create a Jira story for each module/ });
  await expect(stories).not.toBeChecked();
  await expect(dialog.getByRole('button', { name: 'Add 1 module', exact: true })).toBeVisible();
  // The modules it has already are listed above the new ones.
  await expect(dialog.getByRole('list', { name: 'Modules it has' }).getByRole('listitem')).toHaveCount(2);
  await page.waitForTimeout(300);
  await shot(page, 'split-jira-stories');
  await stories.check();
  // The form sits exactly over the card's panel.
  const [form, panel] = await Promise.all([dialog.boundingBox(), page.locator('[data-hub-panel="TEAM-7"]').boundingBox()]);
  expect(form).toEqual(panel);
  await dialog.getByRole('button', { name: 'Add 1 module and Jira story' }).click();
  await expect.poll(() => writes.length).toBe(1);
  expect(writes[0]).toMatchObject({ path: 'outcomes/TEAM-7/split', body: { jira_stories: true, modules: [{ title: 'Invite emails', assignee: 'bo' }] } });
});

test('people: commitments, waits, live sessions, other work', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#people');
  const main = page.locator('.main-pane');
  for (const text of ['Ana', 'Renewals reminders', 'ENG-31 merged', 'Flaky date test in billing', 'Upgrade the test runner']) await expect(main.getByText(text).first()).toBeVisible();
  await shot(page, 'people');
});

test('inbox and settings', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#inbox');
  await expect(page.getByText('Staging database password')).toBeVisible();
  await shot(page, 'inbox');
  await page.goto('/hub/#settings');
  await expect(page.getByText('Work laptop')).toBeVisible();
  await expect(page.getByRole('link', { name: 'Settings' })).toHaveAttribute('aria-current', 'page');
  await expect(page.getByRole('link', { name: 'Inbox' })).not.toHaveAttribute('aria-current', 'page');
  await expect(page.getByText('[link.private]')).toBeVisible();
  await shot(page, 'settings');
});

test('a new laptop token and the command that asks for it are copied apart', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await mock(page);
  await page.route('**/hub/api/tokens', (route) =>
    route.request().method() === 'POST' ? route.fulfill({ json: { token: 'lhub_demo' } }) : route.fallback(),
  );
  await page.goto('/hub/#settings');
  await page.getByRole('button', { name: 'New laptop token' }).click();
  await page.getByLabel('Laptop name').fill('New laptop');
  await page.getByRole('button', { name: 'Make token' }).click();
  const once = page.locator('[data-new-token]');
  const clipboard = () => page.evaluate(() => navigator.clipboard.readText());
  await once.getByRole('button', { name: 'Copy command' }).click();
  await expect.poll(clipboard).toBe(`loom link join ${new URL(page.url()).origin}`);
  await once.getByRole('button', { name: 'Copy token' }).click();
  await expect.poll(clipboard).toBe('lhub_demo');
  await shot(page, 'settings-token');
});

test('insights mounts the team charts', async ({ page }) => {
  await mock(page);
  await page.goto('/hub/#insights');
  await expect(page.locator('.main-pane h1')).toBeVisible();
  await shot(page, 'insights');
});

test('a card is a link: the address follows the panel, Copy link copies it, old links still open', async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { copied: string[] };
    w.copied = [];
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: async (t: string) => void w.copied.push(t) } });
  });
  await mock(page);
  await page.goto('/hub/board');
  await page.locator('[data-card="TEAM-6"] .title').click();
  const panel = page.locator('[data-hub-panel="TEAM-6"]');
  await expect(panel).toBeVisible();
  await expect.poll(() => new URL(page.url()).pathname).toBe('/hub/board/TEAM-6');
  await page.waitForTimeout(300);
  await shot(page, 'card-panel-link');
  await panel.getByRole('button', { name: 'Copy link' }).click();
  await expect(panel.getByRole('button', { name: 'Link copied' })).toHaveText('Copied');
  expect(await page.evaluate(() => (window as unknown as { copied: string[] }).copied)).toEqual([`${new URL(page.url()).origin}/hub/board/TEAM-6`]);
  await page.waitForTimeout(300);
  await shot(page, 'card-panel-copy-link');
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.waitForTimeout(300);
  await shot(page, 'card-panel-copy-link-dark');
  await page.emulateMedia({ colorScheme: 'light' });

  await page.keyboard.press('Escape');
  await expect(panel).toBeHidden();
  expect(new URL(page.url()).pathname).toBe('/hub/board');
  await page.goBack();
  await expect(panel).toBeVisible();
  await page.goBack();
  await expect(panel).toBeHidden();
  await page.getByRole('link', { name: 'People' }).click();
  expect(new URL(page.url()).pathname).toBe('/hub/people');

  // A card opened from another page keeps that page under it, and closing returns to its address.
  await page.locator('[data-card="TEAM-10"]').first().click();
  await expect.poll(() => new URL(page.url()).pathname).toBe('/hub/board/TEAM-10');
  await expect(page.locator('[data-hub-page="people"]')).toBeVisible();
  await page.keyboard.press('Escape');
  expect(new URL(page.url()).pathname).toBe('/hub/people');

  await page.goto('/hub/#board/TEAM-4');
  await expect(page.locator('[data-hub-panel="TEAM-4"]')).toBeVisible();
  expect(new URL(page.url()).pathname + new URL(page.url()).hash).toBe('/hub/board/TEAM-4');

  // One person's laptop item opens in its card, its row marked.
  await page.goto('/hub/board/ana/ENG-32');
  await expect(page.locator('[data-hub-panel="TEAM-4"] li[aria-current="true"]')).toContainText('ENG-32');
  await page.waitForTimeout(400);
  await shot(page, 'card-panel-item-focus');

  await page.goto('/hub/board/TEAM-99');
  await expect(page.getByRole('status').filter({ hasText: "TEAM-99 isn't on the board. It was closed or never existed." })).toBeVisible();
  await expect(page.locator('[data-hub-panel]')).toHaveCount(0);
  await expect(page.getByRole('alert')).toHaveCount(0);
  await shot(page, 'board-missing-card');
  await page.goto('/hub/board/dee/ENG-58');
  await expect(page.getByRole('status').filter({ hasText: "Dee's ENG-58, “Upgrade the test runner”, isn't under a card" })).toBeVisible();
});

test('signed out, Sign in carries the page back', async ({ page }) => {
  await page.route('**/hub/api/**', (route) => route.fulfill({ status: 401, json: { error: { message: 'not signed in' } } }));
  await page.goto('/hub/board/TEAM-4');
  await expect(page.getByRole('link', { name: 'Sign in' })).toHaveAttribute('href', '/hub/login?next=%2Fhub%2Fboard%2FTEAM-4');
});
