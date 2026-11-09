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

  await page.goto('/room');
  await expect(page.locator(`.presence [data-member="${names.get(PEER)}"]`)).toBeVisible();
  const post = page.locator(`.stream [data-post="${asked.id}"]`);
  await expect(post).toContainText('Send me the final heads');
  await expect(post.getByTitle('asks')).toBeVisible();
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

test('an item has its own channel at /room/CER-n; the owner writes, pins and searches there', async ({ page }) => {
  const work = loom<{ work: { id: string } }>(['work', 'new', 'Room thread', '--repo', 'acme-engineering', '--type', 'chore', '--horizon', 'now']).work.id;
  loom(['room', 'say', '--to', 'all', '--work', work, `Screens are in for ${work}; QA deploy is green`], { LOOM_SESSION: SESSION });

  await page.goto('/room');
  await page.locator(`.channels [data-channel="${work}"]`).click();
  await expect(page).toHaveURL(`/room/${work}`);
  const stream = page.locator('.stream');
  await expect(stream).toContainText('QA deploy is green');
  await expect(stream.locator('.card').first()).toContainText('Room thread');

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
  await page.getByRole('button', { name: 'Channels' }).click();
  await expect(page.locator('.channels')).toBeVisible();
  await page.locator('.channels [data-channel="owner"]').click();
  await expect(page).toHaveURL('/room/owner');
  await expect(page.locator('.channels')).toBeHidden();
  await page.getByRole('button', { name: 'Who is here' }).click();
  await expect(page.locator('.presence')).toBeVisible();
});
