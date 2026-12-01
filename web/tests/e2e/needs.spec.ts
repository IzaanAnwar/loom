import { mkdirSync, writeFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';
import { SESSION, loom, root, seeded, signIn } from './loom';

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
});

const ask = (what: string, options: string[]) =>
  loom<{ id: string }>(
    ['decide', 'ask', what, `${what}?`, `the ${what.toLowerCase()} waits`, '--work', seeded().retry,
      '--situation', `Nobody has decided whether to ${what.toLowerCase()} yet`,
      ...options.flatMap((o) => ['--option', o, '--does', `${o.toLowerCase()} happens`])],
    { LOOM_SESSION: SESSION },
  ).id;

// CER-579: Needs you is a compact queue: ten asks fit on one laptop screen, j/k move, a number key answers.
test('ten open asks fit on one laptop screen and the keys answer them', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const topics = [
    'Rotate the staging signing keys', 'Archive invoices older than a year', 'Raise the webhook timeout',
    'Drop the legacy export endpoint', 'Pin the base image digest', 'Turn on weekly digest emails',
    'Move nightly backups to cold storage', 'Split the billing worker queue', 'Retire the beta onboarding banner',
    'Shorten session cookie lifetime',
  ];
  const ids = topics.map((t) => ask(t, ['Yes', 'No', 'Later']));
  await page.goto('/now');
  const last = page.locator(`[data-row="${ids[9]}"]`);
  await expect(last).toBeVisible();
  const box = await last.boundingBox();
  expect(box && box.y + box.height).toBeLessThanOrEqual(900);

  // The first row is only previewed: a number key does nothing until the owner chooses an ask.
  const rows = page.locator('[data-row]');
  const firstId = await rows.first().getAttribute('data-row');
  await expect(page.locator(`[data-now="${firstId}"]`)).toBeVisible();
  await page.keyboard.press('1');
  await expect(page.locator('[data-key-hint]')).toContainText('choose');
  await expect(page.locator(`[data-row="${firstId}"]`)).toHaveCount(1);
  // The first j chooses the previewed ask; the next moves to the next one, k back.
  await page.keyboard.press('j');
  await expect(page.locator(`[data-row="${firstId}"][data-chosen]`)).toHaveCount(1);
  await page.keyboard.press('j');
  const secondId = await rows.nth(1).getAttribute('data-row');
  await expect(page.locator(`[data-now="${secondId}"]`)).toBeVisible();
  await page.keyboard.press('k');
  await expect(page.locator(`[data-now="${firstId}"]`)).toBeVisible();
  await page.keyboard.press('j');

  // 2 answers the selected ask with its second option, and the next ask takes its place.
  const target = ids.includes(secondId!) ? secondId! : ids[1];
  if (target !== secondId) await page.locator(`[data-row="${target}"] .ask`).click();
  // A number key right after the selection moved is ignored, so a doubled press never answers an unread ask.
  await page.keyboard.press('2');
  await expect(page.locator(`[data-row="${target}"]`)).toHaveCount(1);
  await page.waitForTimeout(800);
  await page.keyboard.press('2');
  await expect(page.locator(`[data-row="${target}"]`)).toHaveCount(0);
  expect(loom<{ answer: string }>(['decide', 'show', target]).answer).toBe('No');
  await expect(page.locator('[data-now]')).toHaveCount(1);
});

// CER-574 review: a key meant for one ask never lands on another.
test('keys answer only the chosen ask, never one that moved under the owner', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const q1 = ask('Rename the nightly report', ['Rename it', 'Keep the name']);
  const q2 = ask('Archive the old dashboards', ['Archive them', 'Leave them']);
  await page.goto('/now');
  // Each ask is its own decision (the queue may still hold earlier tests' asks).
  expect(new Set([q1, q2]).size).toBe(2);
  await page.locator(`[data-row="${q1}"] .ask`).click();
  await expect(page.locator(`[data-row="${q1}"][data-chosen]`)).toHaveCount(1);
  await page.waitForTimeout(800);

  // A new ask arrives (it may sort first): the next key press waits, and the chosen ask stays chosen.
  const q3 = ask('Rotate the deploy token', ['Rotate now', 'Rotate next week']);
  await expect(page.locator(`[data-row="${q3}"]`)).toHaveCount(1);
  await page.keyboard.press('1');
  await expect(page.locator('[data-key-hint]')).toContainText('changed');
  expect(loom<{ state: string }>(['decide', 'show', q3]).state).toBe('open');
  expect(loom<{ state: string }>(['decide', 'show', q1]).state).toBe('open');
  await expect(page.locator(`[data-row="${q1}"][data-chosen]`)).toHaveCount(1);

  // The help dialog is open: keys belong to it.
  await page.waitForTimeout(2100);
  await page.keyboard.press('?');
  await page.keyboard.press('1');
  expect(loom<{ state: string }>(['decide', 'show', q1]).state).toBe('open');
  await page.keyboard.press('Escape');

  // Holding a key answers one ask, not the next one too.
  await page.locator(`[data-row="${q1}"] .ask`).click();
  await page.waitForTimeout(800);
  await page.keyboard.down('1');
  await page.waitForTimeout(1500);
  await page.keyboard.up('1');
  await expect(page.locator(`[data-row="${q1}"]`)).toHaveCount(0);
  const open = [q2, q3].filter((id) => loom<{ state: string }>(['decide', 'show', id]).state === 'open');
  expect(open).toHaveLength(2);
});

test('Enter on a focused answer chip sends that answer', async ({ page }) => {
  const q = ask('Turn off the legacy webhook', ['Turn it off', 'Leave it on']);
  await page.goto('/now');
  const row = page.locator(`[data-row="${q}"]`);
  await expect(row).toHaveCount(1);
  const chip = row.locator('.chip').last();
  const label = (await chip.textContent())?.trim();
  await chip.focus();
  await page.keyboard.press('Enter');
  await expect(row).toHaveCount(0);
  expect(loom<{ answer: string }>(['decide', 'show', q]).answer).toBe(label);
});

// CER-574 review: two keyboard answers in a row keep the short read pause, not the "queue changed" one.
test('answering with keys twice in a row needs only the read pause', async ({ page }) => {
  // Distinct words and options: the shared test database still holds earlier tests' answered asks.
  const a = ask('Shrink log retention to a week', ['Seven days', 'Thirty days']);
  const b = ask('Turn on slow query capture', ['Capture now', 'Skip capture']);
  await page.goto('/now');
  await page.locator(`[data-row="${a}"] .ask`).click();
  await page.waitForTimeout(800);
  await page.keyboard.press('1');
  await expect(page.locator(`[data-row="${a}"]`)).toHaveCount(0);
  const next = await page.locator('[data-row][data-chosen]').getAttribute('data-row');
  expect(next).toBeTruthy();
  await page.waitForTimeout(800);
  await page.keyboard.press('1');
  await expect(page.locator(`[data-row="${next}"]`)).toHaveCount(0);
  await expect(page.locator('[data-key-hint]')).toHaveCount(0);
  void b;
});

// CER-645: an ask stands alone: the question as its headline, what it is about, why it matters (always), the owner's
// earlier answer on the item, commands kept for agents, and Explain more instead of asking in chat.
test('an ask stands alone, and Explain more keeps it open until the asker rewords it', async ({ page }) => {
  const s = seeded();
  const first = loom<{ id: string }>(['decide', 'ask', 'Pick the export format', 'CSV or JSON?', 'the export waits',
    '--option', 'CSV', '--option', 'JSON', '--work', s.docs]).id;
  loom(['decide', 'answer', first, 'CSV']);
  const d = loom<{ id: string }>(
    ['decide', 'ask', `From Sora, ${s.docs} runbook export, round 1 of 2`,
      `From Sora, ${s.docs} runbook export, round 1 of 2. The CSV export is built. Which columns should it carry first? Agents then run \`loom decide wait ${first}\`.`,
      "Sora's next step", '--situation', 'The export is built and nobody picked its columns',
      '--option', 'All', '--does', 'every column goes out', '--option', 'Core', '--does', 'five columns go out',
      '--distinct-from', first],
    { LOOM_SESSION: SESSION },
  ).id;
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto('/now');
  await page.locator(`[data-row="${d}"]`).click();
  const card = page.locator(`[data-now="${d}"]`);
  await expect(card.locator('.headline')).toHaveText('Which columns should it carry first?');
  await expect(card.locator('[data-origin]')).toContainText(`From Sora, ${s.docs} runbook export`);
  await expect(card.locator('[data-about]')).toContainText(`About ${s.docs}`);
  await expect(card.locator('[data-part="why"]')).toContainText('waits on your answer');
  await expect(card.locator('[data-earlier]')).toContainText(first);
  await expect(card.locator('[data-earlier]')).toContainText('“CSV”');
  await expect(card.locator('.ask')).not.toContainText('loom decide wait');
  await expect(card.locator('.for-agents')).toContainText(`loom decide wait ${first}`);

  await card.locator('[data-explain]').click();
  await expect(card.locator('[data-explain-asked]')).toBeVisible();
  expect(loom<{ state: string }>(['decide', 'show', d]).state).toBe('open');
  loom(['decide', 'reword', d, '--why', 'The runbook export ships with the next release and waits on the columns'], { LOOM_SESSION: SESSION });
  await page.reload();
  await page.locator(`[data-row="${d}"]`).click();
  await expect(card.locator('[data-explain-asked]')).toHaveCount(0);
  await expect(card.locator('[data-part="why"]')).toContainText('ships with the next release');
});

// D-1023: a merge gate gives the owner something to judge: the PR, why it is gated, the screenshots for a UI gate,
// and what Approve and Hold do.
test('a UI merge gate shows its PR, its screenshots and what each answer does', async ({ page }) => {
  const s = seeded();
  mkdirSync(`${root}clones/shots`, { recursive: true });
  // A 1×1 PNG: enough for the reader to serve it as an image.
  writeFileSync(`${root}clones/shots/gate.png`, Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC', 'base64'));
  loom(['evidence', 'add', '--work', s.planned, '--kind', 'screenshot', '--note', `Desktop: ${root}clones/shots/gate.png`]);
  const pr = 'https://github.com/acme/acme-app/pull/9401';
  const g = loom<{ id: string }>(['decide', 'ask', 'Merge gate: acme-app#9401 needs screenshot approval (ui)', 'Approve the screenshots before merge',
    `${s.planned} merge (${pr})`, '--kind', 'approval', '--gate', 'merge', '--option', 'Approve', '--option', 'Hold', '--work', s.planned]).id;
  await page.goto('/now');
  await page.locator(`[data-row="${g}"]`).click();
  const card = page.locator(`[data-now="${g}"]`);
  await expect(card.locator('.headline')).toHaveText('Approve the screenshots of acme-app#9401?');
  await expect(card.locator('[data-gate] .pr a')).toHaveAttribute('href', pr);
  await expect(card.locator('[data-gate] .reason')).toContainText('what people see');
  const img = card.locator('[data-gate] .shots img');
  await expect(img).toHaveAttribute('src', `/api/docs/file${root}clones/shots/gate.png`);
  await expect.poll(() => img.evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBe(1);
  await expect(card.getByRole('button', { name: /^Approve/ })).toContainText('Merges the PR once its checks pass');
  // No session holds the PR: Hold says nobody is told rather than promise it (review S10), and a gate is never
  // offered as "no longer needed".
  await expect(card.getByRole('button', { name: /^Hold/ })).toContainText('nobody is told');
  await expect(card.locator('[data-still-needed]')).toHaveCount(0);
});
