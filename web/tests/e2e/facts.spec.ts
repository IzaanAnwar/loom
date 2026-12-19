import { expect, test } from '@playwright/test';
import { seeded, signIn } from './loom';

const s = seeded();
const STALE =
  'GitHub sync stalled: the last success was 35m ago, so PR heads, CI and reviews may be stale. Cause: a gh call hung and was stopped at its deadline. Fix: check the network, then `loom sync gh`.';

test.beforeEach(async ({ page }) => {
  await page.goto(signIn());
});

// LOOM-284: staleness says its cause and fix on Home and on Now.
test('a stale sync shows its cause and fix on Home and Now', async ({ page }) => {
  await page.route('**/api/home', async (route) => {
    const home = await (await route.fetch()).json();
    await route.fulfill({ json: { ...home, sync_stalled: STALE } });
  });
  await page.route('**/api/now', async (route) => {
    const now = await (await route.fetch()).json();
    const conflict = { kind: 'same_question', decision: 'D-7', other: 'D-8', what: 'Ship landing', standing: 'Ship', other_answer: 'Wait', at: '2026-11-03T11:00:00.000Z' };
    await route.fulfill({ json: { ...now, sync_stalled: STALE, needs: { ...now.needs, conflicts: [conflict], count: now.needs.count + 1 } } });
  });
  await page.goto('/');
  await expect(page.locator('[data-sync="stalled"]').first()).toContainText('Cause: a gh call hung');
  // LOOM-306: what the cards don't show is counted once, in words ("27 more" under no cards read as garbage).
  await expect(page.locator('.needs [data-needs-rest]')).toHaveText(/^\d+ (more waiting on you|waiting on you: reviews, messages or answers that disagree)$/);
  await page.goto('/now');
  await expect(page.locator('[data-page="now"] [data-sync="stalled"]')).toContainText('Fix: check the network');
  await expect(page.locator('[data-conflicts]')).toContainText('Answered “Ship” and “Wait”', { timeout: 5000 });
  await page.unrouteAll({ behavior: 'ignoreErrors' });
});

// LOOM-284: a session's subagents show under it with their own item, on Home and in the room.
test('subagents show under their session with their item', async ({ page }) => {
  await page.route('**/api/cards', async (route) => {
    const cards = await (await route.fetch()).json();
    cards[0] = {
      ...cards[0],
      status: 'working',
      subagents: 1,
      subs: [
        {
          handle: `${cards[0].handle}/builder-1`,
          kind: 'builder',
          status: 'working',
          item: { id: s.alerts, title: 'Expiring-certificate alerts', stage: 'building' },
          doing: `waiting for the heavy lock, then running the app tests for ${s.alerts}`,
          waiting_on: 'the heavy lock (2 of 2 in the queue)',
        },
      ],
    };
    await route.fulfill({ json: cards });
  });
  await page.goto('/');
  await expect(page.locator('.sessions .sub')).toContainText(`running the app tests for ${s.alerts}`);
  await expect(page.locator('.sessions .sub .wait')).toContainText('waits on the heavy lock (2 of 2 in the queue)');
  await page.goto('/room');
  await expect(page.locator('.presence .sublist')).toContainText(s.alerts);
  await page.unrouteAll({ behavior: 'ignoreErrors' });
});

// LOOM-275: a teammate's PR that names the item by number is proposed, with Link and "Not this item".
test('a proposed PR link waits on the item page for the owner', async ({ page }) => {
  const url = 'https://github.com/acme/rdap/pull/27';
  let linked = '';
  await page.route(`**/api/work/${s.retry}`, async (route) => {
    const view = await (await route.fetch()).json();
    view.proposed_prs = linked ? [] : [{ url, work_id: s.retry, repo: 'acme/rdap', number: 27, author: 'ana-gh', branch: `${s.retry.toLowerCase()}-rdap-cache`, at: '2026-11-03T11:00:00.000Z' }];
    await route.fulfill({ json: view });
  });
  await page.route(`**/api/work/${s.retry}/prs/dismiss`, async (route) => {
    linked = 'dismissed';
    await route.fulfill({ json: {} });
  });
  await page.goto(`/work/${s.retry}`);
  const box = page.locator('[data-proposed]');
  await expect(box).toContainText('rdap#27');
  await expect(box).toContainText('by ana-gh');
  await box.getByRole('button', { name: 'Not this item' }).click();
  await expect(box).toHaveCount(0);
  await page.unrouteAll({ behavior: 'ignoreErrors' });
});

// LOOM-311: an unreachable session and one not answering show on Home and Now with the cause and the fix.
test('unreachable and not-answering sessions show their cause and fix on Home and Now', async ({ page }) => {
  const reach = {
    unreachable: [
      { session_id: 'sid-old', name: 'Sora', cause: 'no_wake_module', since: '2026-11-03T18:05:00.000Z', why: 'it runs a loom plugin without the wake module (an old plugin), so nothing can wake it', fix: '`loom plugin update`, then restart it: `/exit` and `claude --resume sid-old`' },
    ],
    not_answering: [
      { session_id: 'sid-yuki', name: 'Yuki', request: 'M-40', from: 'Kaze', since: '2026-11-03T18:05:00.000Z', why: 'it was woken with the request again and hasn\'t replied' },
    ],
  };
  await page.route('**/api/home', async (route) => route.fulfill({ json: { ...(await (await route.fetch()).json()), reach } }));
  await page.route('**/api/now', async (route) => route.fulfill({ json: { ...(await (await route.fetch()).json()), reach } }));
  for (const path of ['/', '/now']) {
    await page.goto(path);
    const box = page.locator('[data-reach]');
    await expect(box.locator('[data-unreachable="no_wake_module"]')).toContainText("Sora can't be reached");
    await expect(box.locator('[data-unreachable="no_wake_module"]')).toContainText('Fix: `loom plugin update`');
    await expect(box.locator('[data-not-answering="M-40"]')).toContainText("Yuki isn't answering (since");
  }
  await page.unrouteAll({ behavior: 'ignoreErrors' });
});
