import { execFileSync } from 'node:child_process';
import { expect, test } from '@playwright/test';
import { SESSION, bin, env, loom, signIn } from './loom';

const PEER = 'e2e-peer-0002';

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
});

function startPeer() {
  execFileSync(bin, ['hook', 'session-start'], {
    env: env(),
    input: JSON.stringify({ session_id: PEER, cwd: '/repo/acme-engineering', source: 'startup', hook_event_name: 'SessionStart' }),
  });
  execFileSync(bin, ['hook', 'context'], {
    env: env(),
    input: JSON.stringify({ session_id: PEER, hook_event_name: 'UserPromptSubmit', prompt: 'go on' }),
  });
  const members = loom<{ members: { session_id: string; handle: string; parent?: string }[] }>(['room', 'who']).members;
  return new Map(members.filter((m) => !m.parent).map((m) => [m.session_id, m.handle]));
}

test('the room shows who is here, an open request as a waiting strip, and its thread with replies', async ({ page }) => {
  const names = startPeer();
  const asked = loom<{ id: string }>(['room', 'ask', '--to', SESSION, 'Send me the final heads', '--by', '30m'], { LOOM_SESSION: PEER });

  await page.goto('/room/all');
  await expect(page.locator(`.presence [data-member="${names.get(PEER)}"]`)).toBeVisible();
  const post = page.locator(`.stream [data-post="${asked.id}"]`);
  await expect(post).toContainText('Send me the final heads');
  await expect(post.locator('.kind.request')).toHaveText('question');
  await expect(page.locator(`[data-waiting="${asked.id}"]`)).toContainText('waiting');

  loom(['room', 'reply', '--to', asked.id, 'app 3f2a1c'], { LOOM_SESSION: SESSION });
  await expect(post.getByRole('button', { name: /1 reply/ })).toBeVisible();
  await expect(page.locator(`[data-waiting="${asked.id}"]`)).toHaveCount(0);

  await post.getByRole('button', { name: /1 reply/ }).click();
  await expect(page).toHaveURL(new RegExp(`thread=${asked.id}`));
  const pane = page.locator(`[data-thread-pane="${asked.id}"]`);
  await expect(pane).toContainText('app 3f2a1c');
  await pane.getByLabel('Message').fill('Thanks, merge when green');
  await pane.getByLabel('Message').press('Enter');
  await expect(pane).toContainText('Thanks, merge when green');
  const view = loom<{ replies: { text: string; from_actor: string }[] }>(['room', 'show', asked.id]);
  expect(view.replies.at(-1)).toMatchObject({ text: 'Thanks, merge when green', from_actor: 'owner' });
  await page.keyboard.press('Escape');
  await expect(pane).toHaveCount(0);
});

test('an item has its own channel at /room/ITEM-n; the owner writes, pins and searches there', async ({ page }) => {
  const work = loom<{ work: { id: string } }>(['work', 'new', 'Room thread', '--repo', 'acme-engineering', '--type', 'chore', '--horizon', 'now']).work.id;
  loom(['room', 'say', '--to', 'all', '--work', work, `Screens are in for ${work}; QA deploy is green`], { LOOM_SESSION: SESSION });

  await page.goto('/room');
  await page.locator(`.channels [data-channel="${work}"]`).click();
  await expect(page).toHaveURL(`/room/${work}`);
  const stream = page.locator('.stream');
  await expect(stream).toContainText('QA deploy is green');
  // The item's own id is a link in the text; its channel shows no chip for it.
  await expect(stream.locator('a.ref').first()).toHaveText(work);
  await expect(stream.locator('.chip')).toHaveCount(0);

  const box = page.locator('#room-text');
  await box.fill('First line');
  await box.press('Shift+Enter');
  await box.pressSequentially('second line');
  await box.press('Enter');
  await expect(stream).toContainText('second line');
  const thread = loom<{ text: string; from_actor: string }[]>(['room', 'thread', work]);
  expect(thread.at(-1)).toMatchObject({ text: 'First line\nsecond line', from_actor: 'owner' });

  await box.fill('/pin QA DB login: 1Password, vault Eng');
  await box.press('Enter');
  await expect(page.locator('[data-pin]').filter({ hasText: 'QA DB login' })).toBeVisible();

  await box.fill('/nope hi');
  await box.press('Enter');
  await expect(page.getByRole('status').filter({ hasText: 'Unknown command /nope' })).toBeVisible();

  await page.getByLabel('Search the room').fill('green');
  await expect(stream).toContainText('Search “green”');
  await expect(stream.locator('[data-msg]').filter({ hasText: 'QA deploy is green' })).toBeVisible();
});

test('unread counts per channel, the keys walk the stream, and Esc marks the channel read', async ({ page }) => {
  const names = startPeer();
  const work = loom<{ work: { id: string } }>(['work', 'new', 'Keyboard room', '--repo', 'acme-engineering', '--type', 'chore', '--horizon', 'now']).work.id;
  loom(['room', 'say', '--to', 'all', '--work', work, 'one for the keys'], { LOOM_SESSION: PEER });
  loom(['room', 'say', '--to', 'all', '--work', work, 'two for the keys'], { LOOM_SESSION: PEER });

  await page.goto('/room/owner');
  const row = page.locator(`.channels [data-channel="${work}"]`);
  await expect(row.getByLabel(/unread/)).toHaveText('2');
  const channels = loom<{ id: string; unread: number }[]>(['room', 'channels']);
  expect(channels.find((c) => c.id === work)?.unread).toBe(2);

  await row.click();
  await expect(page.locator('.stream')).toContainText('two for the keys');
  await expect(row.getByLabel(/unread/)).toHaveCount(0);
  await page.locator('.stream').click({ position: { x: 5, y: 5 } });
  await page.keyboard.press('j');
  await expect(page.locator('.stream [data-post]:focus')).toContainText('two for the keys');
  await page.keyboard.press('k');
  await expect(page.locator('.stream [data-post]:focus')).toContainText('one for the keys');
  await page.keyboard.press('r');
  await expect(page.locator('[data-thread-pane]')).toBeVisible();
  await page.keyboard.press('Escape');
  await page.locator('.stream').click({ position: { x: 5, y: 5 } });
  await page.keyboard.press(']');
  await expect(page).not.toHaveURL(`/room/${work}`);
  expect(names.size).toBeGreaterThan(0);
});

test('on a phone the channels and people are sheets', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/room');
  await expect(page.locator('.channels')).toBeHidden();
  await page.getByRole('button', { name: /^Channels/ }).click();
  await expect(page.locator('.channels')).toBeVisible();
  await page.locator('.channels [data-channel="owner"]').click();
  await expect(page).toHaveURL('/room/owner');
  await expect(page.locator('.channels')).toBeHidden();
  await page.getByRole('button', { name: 'Who is here' }).click();
  await expect(page.locator('.presence')).toBeVisible();
});

// LOOM-309: at phone width nothing runs off the screen, the nav folds into a menu, and a repo named two ways is one
// channel under its short name.
test('at 390 the room has no horizontal scroll, the nav is a menu, and each repo is one channel', async ({ page }) => {
  loom(['room', 'say', '--to', 'repo:acme-engineering', 'full name'], { LOOM_SESSION: SESSION });
  loom(['room', 'say', '--to', 'repo:engineering', 'short name'], { LOOM_SESSION: SESSION });
  const long = 'A long agent update. '.repeat(30);
  loom(['room', 'say', '--to', 'all', long], { LOOM_SESSION: SESSION });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/room/all');
  await expect(page.locator('.stream')).toContainText('A long agent update');
  const over = await page.evaluate(() => {
    const vw = document.documentElement.clientWidth;
    const out = [...document.querySelectorAll<HTMLElement>('body *')].filter((el) => {
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.right > vw + 1 && el.checkVisibility({ visibilityProperty: true });
    });
    return { page: document.documentElement.scrollWidth - vw, elements: out.map((e) => `${e.tagName}.${e.className}`).slice(0, 5) };
  });
  expect(over).toEqual({ page: 0, elements: [] });
  await expect(page.getByRole('link', { name: 'Board' })).toBeHidden();
  await page.getByRole('button', { name: /^Menu/ }).click();
  await expect(page.getByRole('link', { name: 'Board' })).toBeVisible();
  await page.getByRole('link', { name: 'Board' }).click();
  await expect(page).toHaveURL(/\/board/);
  await expect(page.getByRole('link', { name: 'Board' })).toBeHidden();

  const channels = loom<{ id: string; label: string; kind: string }[]>(['room', 'channels']).filter((c) => c.kind === 'repo');
  const labels = channels.map((c) => c.label);
  expect(new Set(labels).size).toBe(labels.length);
  expect(labels).toContain('engineering');
  expect(labels).not.toContain('acme-engineering');
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/room/repo:engineering');
  await expect(page.locator('.stream')).toContainText('full name');
  await expect(page.locator('.stream')).toContainText('short name');
  // A long message shows its first lines and "Show all".
  await page.goto('/room/all');
  const post = page.locator('.stream [data-post]').filter({ hasText: 'A long agent update' }).last();
  await expect(post.getByRole('button', { name: 'Show all' })).toBeVisible();
  const lines = await post.locator('.text .md').evaluate((el) => Math.round(el.getBoundingClientRect().height / parseFloat(getComputedStyle(el).lineHeight)));
  expect(lines).toBe(6);
});

// LOOM-311 review: an asker that ends drops off the waiting strip live; on a phone Esc closes the menu first (not
// marking the channel read) and returns focus to it; presence counts active and quiet; search has room.
test('the strip drops an ended asker live, Esc closes the phone menu first, and the header counts read true', async ({ page }) => {
  const names = startPeer();
  const asked = loom<{ id: string }>(['room', 'ask', '--to', SESSION, 'Is the QA deploy done?'], { LOOM_SESSION: PEER });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/room/all');
  await expect(page.locator(`[data-waiting="${asked.id}"]`)).toBeVisible();
  const reads: string[] = [];
  page.on('request', (r) => r.url().endsWith('/api/room/read') && reads.push(r.url()));

  // Shift+Esc on the room marks every channel read; with the menu open it only closes the menu.
  const menu = page.getByRole('button', { name: /^Menu/ });
  await menu.click();
  await expect(page.getByRole('link', { name: 'Board' })).toBeVisible();
  await page.keyboard.press('Shift+Escape');
  await expect(page.getByRole('link', { name: 'Board' })).toBeHidden();
  await expect(menu).toBeFocused();
  await page.waitForTimeout(500);
  expect(reads).toEqual([]);

  // LOOM-611: on a phone the search row opens from the channel bar's search, one bar fewer until then.
  await expect(page.getByLabel('Search the room')).toBeHidden();
  await page.getByRole('button', { name: 'Jump to (⌘K)' }).click();
  await expect(page.getByLabel('Search the room')).toBeFocused();
  const search = await page.getByLabel('Search the room').boundingBox();
  expect(search!.width).toBeGreaterThanOrEqual(120);
  await page.getByRole('button', { name: 'Who is here' }).click();
  await expect(page.locator('.presence h3')).toHaveText(/^\d+ active( · \d+ quiet)?$/);
  await page.keyboard.press('Escape');

  execFileSync(bin, ['hook', 'session-end'], {
    env: env(),
    input: JSON.stringify({ session_id: PEER, hook_event_name: 'SessionEnd', reason: 'exit' }),
  });
  await expect(page.locator(`[data-waiting="${asked.id}"]`)).toHaveCount(0, { timeout: 5000 });
  expect(names.size).toBeGreaterThan(0);
});
