import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';
import { bin, env, loom, root, seeded, signIn } from './loom';

// LOOM-316: the room opens on the owner's view; the desk is a private line to each session; files go as paths;
// decision and task cards carry their context, live state and values.
const s = seeded();
const DESK = 'e2e-desk-0003';
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
});

function startDesk(): string {
  execFileSync(bin, ['hook', 'session-start'], {
    env: env(),
    input: JSON.stringify({ session_id: DESK, cwd: '/repo/acme-app', source: 'startup', hook_event_name: 'SessionStart' }),
  });
  execFileSync(bin, ['hook', 'context'], {
    env: env(),
    input: JSON.stringify({ session_id: DESK, hook_event_name: 'UserPromptSubmit', prompt: 'go on' }),
  });
  const members = loom<{ members: { session_id: string; handle: string }[] }>(['room', 'who']).members;
  return members.find((m) => m.session_id === DESK)!.handle;
}

async function noOverflow(page: Page) {
  return page.evaluate(() => {
    const vw = document.documentElement.clientWidth;
    const out = [...document.querySelectorAll<HTMLElement>('body *')].filter((el) => {
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && r.right > vw + 1 && el.checkVisibility({ visibilityProperty: true });
    });
    return { page: document.documentElement.scrollWidth - vw, elements: out.map((e) => `${e.tagName}.${e.className}`).slice(0, 5) };
  });
}

test('a session writes to the desk, the owner answers with a screenshot, and the session reads it as the owner’s', async ({ page }) => {
  const handle = startDesk();
  loom(['desk', 'say', '--work', s.alerts, 'Need the DNS values for the alerts domain'], { LOOM_SESSION: DESK });

  await page.goto('/room');
  await expect(page.locator('[data-owner-view="overview"]')).toBeVisible();
  const row = page.locator(`[data-desk-row="${DESK}"]`);
  await expect(row).toContainText('Need the DNS values');
  await expect(page.locator(`.channels [data-channel="desk:${DESK}"]`).getByLabel(/unread/)).toHaveText('1');
  await row.click();
  await expect(page).toHaveURL(`/room/desk/${DESK}`);
  const stream = page.locator('.desk-stream');
  await expect(stream).toContainText('Need the DNS values');
  await expect(page.locator('.composer .target')).toContainText(`${handle}, privately`);
  await expect(page.locator(`.channels [data-channel="desk:${DESK}"]`).getByLabel(/unread/)).toHaveCount(0);

  await page.locator('[data-attach-input]').setInputFiles({ name: 'record.png', mimeType: 'image/png', buffer: PNG });
  await expect(page.locator('.composer [data-file="record.png"]')).toContainText('ready');
  const box = page.locator('#room-text');
  await box.fill('Here is the screenshot of the record');
  await box.press('Enter');
  await expect(stream).toContainText('Here is the screenshot of the record');
  await expect(stream.locator('.shots img')).toHaveCount(1);

  const inbox = loom<{ type: string; text: string; data: { msg: string; via?: string; files?: { path: string; name: string }[] } }[]>(
    ['inbox', '--session', DESK],
    { LOOM_SESSION: DESK },
  );
  const mine = inbox.filter((i) => i.type === 'msg.received').at(-1)!;
  expect(mine.data.via).toBe('board');
  expect(mine.text).toContain('from the owner, via the board');
  expect(mine.data.files?.[0].name).toBe('record.png');
  expect(mine.text).toContain(mine.data.files![0].path);

  loom(['room', 'reply', '--to', mine.data.msg, 'Got it, adding it now'], { LOOM_SESSION: DESK });
  await expect(stream).toContainText('Got it, adding it now');
});

test('a desk thread pages back to older messages without moving what is read', async ({ page }) => {
  startDesk();
  loom(['setting', 'set', 'room.page', '3', '--why', 'e2e: paging']);
  try {
    for (let i = 0; i < 7; i++) loom(['desk', 'say', `paged word ${i}`], { LOOM_SESSION: DESK });
    await page.goto(`/room/desk/${DESK}`);
    const stream = page.locator('.desk-stream');
    await expect(stream).toContainText('paged word 6');
    await expect(stream).not.toContainText('paged word 3');
    await stream.locator('[data-older]').click();
    await expect(stream).toContainText('paged word 1');
    await expect(stream).not.toContainText('paged word 0');
    await expect(stream.locator('[data-older]')).toBeVisible();
    await stream.locator('[data-older]').click();
    await expect(stream).toContainText('paged word 0');
    const order = await stream.locator('[data-post] .text').allTextContents();
    const paged = order.filter((t) => t.includes('paged word')).map((t) => t.trim());
    expect(paged).toEqual([0, 1, 2, 3, 4, 5, 6].map((i) => `paged word ${i}`));
  } finally {
    loom(['setting', 'set', 'room.page', '--default']);
  }
});

// LOOM-316 review r2 N1: a live refresh keeps the links of the older pages it keeps.
test('an older page keeps its item links when the thread refreshes live', async ({ page }) => {
  startDesk();
  loom(['setting', 'set', 'room.page', '3', '--why', 'e2e: paging']);
  try {
    loom(['desk', 'say', `Older note about ${s.retry}`], { LOOM_SESSION: DESK });
    for (let i = 0; i < 3; i++) loom(['desk', 'say', `filler ${i}`], { LOOM_SESSION: DESK });
    await page.goto(`/room/desk/${DESK}`);
    const stream = page.locator('.desk-stream');
    await expect(stream).toContainText('filler 2');
    await stream.locator('[data-older]').click();
    const old = stream.locator('[data-post]').filter({ hasText: 'Older note about' });
    await expect(old.locator('a.ref')).toHaveText(s.retry);
    loom(['desk', 'say', 'a fresh word'], { LOOM_SESSION: DESK });
    await expect(stream).toContainText('a fresh word');
    await expect(old.locator('a.ref')).toHaveText(s.retry);
  } finally {
    loom(['setting', 'set', 'room.page', '--default']);
  }
});

test('decision and task cards: the before and after side by side, a value copied, Done checked by the agent', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  startDesk();
  writeFileSync(`${root}before.txt`, 'Refunds within 14 days.\nContact support.\n');
  writeFileSync(`${root}after.txt`, 'Refunds within 30 days.\nContact support.\n');
  const approval = loom<{ id: string }>(
    ['decide', 'ask', `The refund wording on the terms page for ${s.retry}`, 'Ship the 30-day refund line on the terms page?', 'the terms page ships with it',
      '--kind', 'approval', '--situation', 'Legal asked for 30 days instead of 14', '--option', 'Ship 30 days', '--does', 'the new wording ships',
      '--option', 'Keep 14 days', '--does', 'the page stays as it is', '--work', s.retry,
      '--before-file', `${root}before.txt`, '--after-file', `${root}after.txt`],
    { LOOM_SESSION: DESK },
  ).id;
  const task = loom<{ id: string }>(
    ['decide', 'ask', 'Add the TXT record in Cloudflare', 'Add this record to the alerts zone', 'the certificate issues',
      '--kind', 'task', '--work', s.alerts, '--field', 'name=_acme-challenge.alerts', '--field', 'type=TXT', '--field', 'value=abc123xyz',
      '--verify', 'dig +short TXT _acme-challenge.alerts.example.com'],
    { LOOM_SESSION: DESK },
  ).id;

  await page.goto('/room/owner');
  const card = page.locator(`[data-card-decision="${approval}"]`);
  // LOOM-611: compact first (what, who asks, why, the answers); Details opens the rest.
  await expect(card.getByRole('button', { name: 'Ship 30 days' })).toBeVisible();
  await expect(card.getByRole('group', { name: 'Before and after' })).toHaveCount(0);
  await card.locator('[data-details]').click();
  await expect(card.getByRole('group', { name: 'Before and after' })).toBeVisible();
  await expect(card.locator('.ln.del')).toHaveText('Refunds within 14 days.');
  await expect(card.locator('.ln.add')).toHaveText('Refunds within 30 days.');
  await expect(card).toContainText('the new wording ships');

  const t = page.locator(`[data-card-decision="${task}"]`);
  await t.locator('[data-details]').click();
  await expect(t.locator('[data-field="type"]')).toContainText('TXT');
  await expect(t).toContainText('dig +short TXT');
  await t.getByRole('button', { name: 'Copy value' }).click();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe('abc123xyz');
  await t.getByRole('button', { name: /^Done/ }).click();
  // Answered, it leaves Needs you and shows as settled with its live state: the agent still has to check it.
  await expect(t).toHaveCount(0);
  const settled = page.locator(`[data-settled="${task}"]`);
  await expect(settled).toHaveAttribute('data-state', 'answered');
  await expect(settled).toContainText('the session acts on it');
  expect(loom<{ state: string; answer: string }>(['decide', 'show', task])).toMatchObject({ state: 'answered', answer: 'Done' });

  loom(['decide', 'check', task, '--pass', 'dig shows abc123xyz'], { LOOM_SESSION: DESK });
  await page.goto('/room');
  await expect(settled).toHaveAttribute('data-state', 'done');
  await expect(settled).toContainText('checked ✓');
});

test('⌘K jumps to an item with its status card, and at 390 the owner’s pages have no horizontal scroll', async ({ page }) => {
  startDesk();
  loom(['room', 'say', '--to', 'all', '--work', s.alerts, `Tests are green on ${s.alerts}`], { LOOM_SESSION: DESK });
  await page.goto('/room');
  await page.keyboard.press('ControlOrMeta+k');
  const sw = page.locator('[data-switcher]');
  await expect(sw).toBeVisible();
  await sw.getByLabel('Jump to').fill(s.alerts);
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(`/room/${s.alerts}`);
  await expect(page.locator(`[data-status="${s.alerts}"]`)).toBeVisible();
  await expect(page.locator(`[data-status="${s.alerts}"] .proofs`)).toContainText('Review');

  await page.setViewportSize({ width: 390, height: 844 });
  for (const path of ['/room', '/room/owner', `/room/desk/${DESK}`, '/room/desk/all', `/room/${s.alerts}`]) {
    await page.goto(path);
    await expect(page.locator('.stream-col')).toBeVisible();
    await page.waitForTimeout(300);
    expect(await noOverflow(page), path).toEqual({ page: 0, elements: [] });
  }
  await page.getByRole('button', { name: /^Channels/ }).click();
  await expect(page.locator('.channels')).toBeVisible();
  await page.locator('.channels [data-channel="overview"]').click();
  await expect(page).toHaveURL('/room');
  await expect(page.locator('.channels')).toBeHidden();
});

// LOOM-611: an ask's Markdown renders (a plan's table is a table, not pipes) on Needs you, in the room and on its
// page; the room counts Needs you once; a session gone a day folds away on the desk as `room who` counts it.
test('a plan table renders everywhere, Needs you counts one set, and a gone session folds away', async ({ page }) => {
  const plan = '| Key | Title |\n|---|---|\n| scope | The scope map |\n| pilot | One flow end to end |\n\nForecast: likely 4 days. <script>window.hit = 1</script>';
  writeFileSync(`${root}plan.md`, plan);
  const d = loom<{ id: string }>(
    ['decide', 'ask', `Plan for ${s.retry}: 2 items`, 'creating the 2 children', '--kind', 'approval', '--work', s.retry,
      '--body-file', `${root}plan.md`, '--situation', 'The plan is drafted', '--option', 'Approve', '--does', 'the items are created',
      '--option', 'Change it', '--does', 'the plan is redrafted'],
    { LOOM_SESSION: 'e2e-plan-0005' },
  ).id;
  loom(['desk', 'say', 'Parked for the night'], { LOOM_SESSION: 'e2e-gone-0006', LOOM_NOW: '2026-10-30T09:00:00Z' });

  await page.goto('/now');
  await page.locator(`[data-row="${d}"]`).click();
  const detail = page.locator(`[data-now="${d}"]`);
  await expect(detail.locator('table th').first()).toHaveText('Key');
  await expect(detail.locator('td', { hasText: 'pilot' })).toBeVisible();
  await expect(detail).not.toContainText('|---|');
  expect(await page.evaluate(() => (window as unknown as { hit?: number }).hit)).toBeUndefined();

  await page.goto(`/decisions/${d}`);
  await expect(page.locator(`[data-decision="${d}"] table`).getByRole('cell', { name: 'scope', exact: true })).toBeVisible();

  await page.goto('/room');
  const badge = await page.locator('#needs-h .n').innerText();
  await expect(page.locator('[data-lede]')).toContainText(`${badge} things need you`);
  const all = page.locator('[data-needs-all]');
  if (await all.count()) await expect(all).toHaveText(`All ${badge}`);
  await expect(page.locator('.channels [data-channel="owner"] .mention')).toHaveText(badge);

  // Its words wait unread, so it is not gone yet; once read it folds away, in the rail and among the people.
  await expect(page.locator('.channels [data-channel="desk:e2e-gone-0006"]')).toBeVisible();
  const origin = new URL(page.url()).origin;
  const read = await page.request.post('/api/room/read', { data: { channel: 'desk:e2e-gone-0006' }, headers: { Origin: origin } });
  expect(read.ok()).toBe(true);
  await page.reload();
  const fold = page.locator('.channels [data-desk-gone]');
  await expect(fold).toHaveText(/Gone \(\d+\)/);
  await expect(page.locator('.channels [data-channel="desk:e2e-gone-0006"]')).toHaveCount(0);
  await fold.click();
  await expect(page.locator('.channels [data-channel="desk:e2e-gone-0006"]')).toBeVisible();
});
