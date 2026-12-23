import { expect, test, type Page } from '@playwright/test';
import { signIn } from '../e2e/loom';

const CARDS = 500;
const STATES = ['backlog', 'todo', 'in_progress', 'in_review', 'done'];

/** A board of CARDS items spread over the columns, built from the real board's first card. */
async function bigBoard(page: Page) {
  await page.route('**/api/board*', async (route) => {
    const board = await (await route.fetch()).json();
    const template = board.columns.flatMap((c: { cards: unknown[] }) => c.cards)[0];
    for (const col of board.columns) col.cards = [];
    for (let i = 0; i < CARDS; i++) {
      const state = STATES[i % STATES.length];
      board.columns[i % STATES.length].cards.push({ ...template, id: `ITEM-${1000 + i}`, title: `Generated item ${i} for the load check`, state });
    }
    await route.fulfill({ json: board });
  });
}

/** Input to updated, laid-out DOM (`work`), and to the next painted frame (`paint`), in ms. */
async function timed(page: Page, act: string): Promise<{ work: number; paint: number }> {
  return page.evaluate(
    (code) =>
      new Promise<{ work: number; paint: number }>((resolve) => {
        const t0 = performance.now();
        new Function(code)();
        queueMicrotask(() =>
          queueMicrotask(() => {
            document.body.getBoundingClientRect();
            const work = performance.now() - t0;
            requestAnimationFrame(() => resolve({ work, paint: performance.now() - t0 }));
          }),
        );
      }),
    act,
  );
}

const median = (xs: number[]) => [...xs].sort((a, b) => a - b)[Math.floor(xs.length / 2)];

test('board performance with 500 cards', async ({ page }) => {
  await page.goto(signIn());
  await bigBoard(page);
  const t0 = Date.now();
  await page.reload();
  const rendered = Math.min(CARDS, STATES.length * 40);
  await expect(page.locator('[data-card]')).toHaveCount(rendered, { timeout: 15_000 });
  const ready = Date.now() - t0;
  const fcp = await page.evaluate(() => performance.getEntriesByName('first-contentful-paint')[0]?.startTime ?? -1);

  await page.locator('[data-card]').first().focus();
  const key = (k: string) =>
    `document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: '${k}', bubbles: true }))`;
  const moves = [];
  for (let i = 0; i < 9; i++) moves.push(await timed(page, key(i % 2 ? 'k' : 'j')));

  const expands = [];
  for (let i = 0; i < 6; i++) expands.push(await timed(page, `document.querySelector('[data-card] .title').click()`));

  const filters = [];
  for (const q of ['Gen', 'Generated item 4', '', 'item 1', '']) {
    const set = `const i = document.getElementById('board-filter'); i.value = ${JSON.stringify(q)}; i.dispatchEvent(new Event('input', { bubbles: true }))`;
    filters.push(await timed(page, set));
  }
  const more = await timed(page, `document.querySelector('.more').click()`);
  const pick = (xs: { work: number; paint: number }[]) => ({
    work: +median(xs.map((x) => x.work)).toFixed(1),
    paint: +median(xs.map((x) => x.paint)).toFixed(1),
  });

  const result = {
    cards: CARDS,
    fcp_ms: Math.round(fcp),
    board_ready_ms: ready,
    key_move_ms: pick(moves),
    expand_ms: pick(expands),
    filter_ms: pick(filters),
    show_more_ms: { work: +more.work.toFixed(1), paint: +more.paint.toFixed(1) },
    rendered_cards: rendered,
  };
  console.log(`PERF ${JSON.stringify(result)}`);
});
