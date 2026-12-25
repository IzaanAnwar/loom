import { expect, test as base, type Page } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'node:fs';
import type { TownDelta, TownSnapshot } from '../src/town/types';
import { busiestWindow, cpuMeter, framesOver, gpuMeterScript, restCounter, shortestGap, untilQuiet } from '../test/idle';
import { RealCore, type Logged } from '../test/real-core';
import { tankLevel } from '../src/town/tank';

// The app's page (`index.html`, `src/main.ts`) against loom's real town core, not the fake: loom-ffi's `town_core`
// example on a stand-in loom home with 200 residents. The snapshot, each kind of delta after the app's wake, the
// page's pacing and its budgets at rest are all measured against a server that answers `town.next` at once.
const RESIDENTS = 200;
/** The page's pacing (pacer.ts): reads at most every PULL_GAP_MS, one safety read per SAFETY_MS while shown. */
const PULL_GAP_MS = 500;
const SAFETY_MS = 30_000;
/** How long the town rests while its reads, frames and CPU are measured: at least a minute. */
const REST_MS = Number(process.env.OFFICE_REST_SECS ?? 75) * 1000;
const BUDGET = { nextPerMinute: 2, restRafRequests: 0, restDrawCalls: 0, restFrames: 0, restCpuPct: 1 };
/** A delta the app woke the page for shows within this. */
const WOKEN_MS = 5_000;

const test = base.extend<{ quietTown: boolean; core: RealCore }>({
  quietTown: [false, { option: true }],
  core: async ({ page, quietTown }, use) => {
    const core = await RealCore.start({ quiet: quietTown });
    await core.attach(page);
    await page.addInitScript({ content: gpuMeterScript() });
    await use(core);
    await core.close();
  },
});

async function open(page: Page) {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  await page.goto('/index.html?theme=light&hour=10.5');
  await expect(page.locator('.town[data-ready="true"]')).toBeVisible({ timeout: 60_000 });
  return errors;
}

/** The host's free disk is live: a reading that crosses a step of the water tower redraws it, once. Those steps,
 *  from the page's figure at `from` through each read's new figure. */
function tankSteps(reads: Logged[], from: number | null | undefined): number {
  let level = from == null ? null : tankLevel(from),
    steps = 0;
  for (const r of reads) {
    if (r.disk === undefined) continue;
    const next = r.disk === null ? null : tankLevel(r.disk);
    if (next !== null && next !== level) steps++;
    level = next;
  }
  return steps;
}

/** The free disk figure the page shows now ("disk 41.2 GB" in its top bar), else the core's (the bar names CI
 *  clouds instead of the disk). */
async function diskNow(page: Page, core: RealCore): Promise<number | undefined> {
  const m = /disk ([\d.]+) GB/.exec((await page.locator('.top-bar').textContent()) ?? '');
  return m ? Number(m[1]) : (await core.call<TownSnapshot>('town.snapshot')).summary.disk_free_gb;
}

const residentRow = (page: Page, id: string) => page.locator(`li[data-key="resident:${id}"]`);
const districtRow = (page: Page, id: string) => page.locator(`li[data-key="district:${id}"]`);

/** The top bar says the core's numbers. */
async function topBarIsCore(page: Page, core: RealCore) {
  const s = (await core.call<TownSnapshot>('town.snapshot')).summary;
  const bar = page.locator('.top-bar');
  await expect(bar).toContainText(`${s.homes} homes · ${s.helpers} helpers`);
  await expect(bar.locator('.needpill')).toHaveText(`${s.need_you} need you`);
  return s;
}

/** Pretends the window is hidden or shown, as WebKit does when the app's window is covered. */
const setHidden = (page: Page, hidden: boolean) =>
  page.evaluate((hidden) => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => (hidden ? 'hidden' : 'visible') });
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);

test.describe('the page on the real town core', () => {
  test.setTimeout(240_000);

  test('the snapshot: 200 residents, and the top bar is the core summary', async ({ page, core }) => {
    const errors = await open(page);
    const snap = await core.call<TownSnapshot>('town.snapshot');
    expect(snap.residents).toHaveLength(RESIDENTS);
    expect(snap.districts.length).toBeGreaterThanOrEqual(6);
    expect(snap.summary.need_you).toBeGreaterThanOrEqual(1);
    expect(snap.blocks.length).toBeGreaterThanOrEqual(1);
    const statuses = new Set(snap.residents.map((r) => r.status));
    for (const s of ['busy', 'idle', 'dark']) expect(statuses).toContain(s);
    await expect(page.locator('li[data-key^="resident:"]')).toHaveCount(RESIDENTS);
    await topBarIsCore(page, core);
    expect(core.calls['town.snapshot']).toBe(1);
    expect(errors).toEqual([]);
  });

  test('the door is Needs you, and no card shows a raw ISO time', async ({ page, core }) => {
    const errors = await open(page);
    const snap = await core.call<TownSnapshot>('town.snapshot');
    const needs = await core.call<{ rows: unknown[]; count: number }>('needs_you.get');
    expect(snap.summary.need_you, "the town's count is Needs you's").toBe(needs.count);
    const card = page.locator('.panel.open');
    const pick = async (t: { kind: string; id: string }) => {
      await page.evaluate((t) => (window as any).townPage.select(t, true), t);
      await expect(card).toBeVisible();
    };
    await pick({ kind: 'place', id: 'door' });
    await expect(card.locator('.law.need')).toHaveCount(needs.count);
    const seen: string[] = [];
    const look = async (t: { kind: string; id: string }, ready?: string) => {
      await pick(t);
      if (ready) await expect(card).not.toContainText(ready);
      seen.push(`${t.kind}:${t.id}`);
      expect(await card.innerText(), `${t.kind} ${t.id}`).not.toMatch(/\d{4}-\d\d-\d\dT\d\d:\d\d/);
    };
    await look({ kind: 'place', id: 'door' });
    const since = snap.residents.find((r) => r.since);
    if (since) await look({ kind: 'resident', id: since.id });
    for (const b of snap.blocks) await look({ kind: 'block', id: b.id });
    await look({ kind: 'place', id: 'hall' }, 'Reading the laws');
    await look({ kind: 'place', id: 'yard' }, 'Reading the yard');
    await look({ kind: 'place', id: 'everyone' });
    await look({ kind: 'place', id: 'memory' });
    const plaque = snap.plaques[0];
    if (plaque) {
      await card.getByRole('button', { name: new RegExp(plaque.name) }).first().click();
      await expect(card).toContainText(/PRs? merged/);
      expect(await card.innerText()).not.toMatch(/\d{4}-\d\d-\d\dT\d\d:\d\d/);
    }
    expect(seen).toContain('place:door');
    expect(since, 'the stand-in has a resident with a since').toBeTruthy();
    expect(snap.blocks.length).toBeGreaterThanOrEqual(1);
    expect(errors).toEqual([]);
  });

  test('deltas: each kind of change, after the wake, shows as the core says', async ({ page, core }) => {
    test.setTimeout(240_000);
    const errors = await open(page);
    const before = await core.call<TownSnapshot>('town.snapshot');

    // a helper ends: it parks on its bench
    const ended = await core.poke('helper_end');
    expect(await core.wake(), 'a run that ends is a fact the app wakes the page for').toBe(true);
    await expect(residentRow(page, ended.resident!)).toHaveAttribute('aria-label', /parked/, { timeout: WOKEN_MS });

    // a PR opens: its district has one more in review
    const shipped = await core.poke('ship');
    const review = before.districts.find((d) => d.id === shipped.district)!.review;
    expect(await core.wake()).toBe(true);
    await expect(districtRow(page, shipped.district!)).toHaveAttribute('aria-label', new RegExp(`, ${review + 1} in review`), { timeout: WOKEN_MS });

    // the last session elsewhere ends: its district leaves the town
    const left = await core.poke('repo_leave');
    await expect(districtRow(page, left.district!)).toHaveCount(1);
    expect(await core.wake()).toBe(true);
    await expect(districtRow(page, left.district!)).toHaveCount(0, { timeout: WOKEN_MS });
    await expect(residentRow(page, left.resident!)).toHaveCount(0);
    const after = await topBarIsCore(page, core);
    expect(after.homes).toBe(before.summary.homes - 1);

    // a home's turn ends: the app wakes the page only if loom recorded a fact, else the safety read shows it
    const flipped = await core.poke('status');
    const woke = await core.wake();
    test.info().annotations.push({ type: 'status wake', description: woke ? 'the app woke the page' : 'no fact moved: shown by the safety read' });
    await expect(residentRow(page, flipped.resident!)).toHaveAttribute('aria-label', new RegExp(`, ${flipped.status}`), { timeout: woke ? WOKEN_MS : SAFETY_MS + WOKEN_MS });
    await topBarIsCore(page, core);
    expect(errors).toEqual([]);
  });

  test('pacing: wakes are coalesced, one read in flight, at most two a second', async ({ page, core }) => {
    await open(page);
    await untilQuiet(page);
    core.holdNextMs = 700;
    const from = Date.now();
    // twenty wakes in two seconds, each after a real change
    for (let i = 0; i < 20; i++) {
      await core.poke(i % 2 ? 'ship' : 'status');
      await core.wakePage();
      await page.waitForTimeout(100);
    }
    await page.waitForTimeout(2000);
    const reads = core.times('town.next', from);
    console.log(JSON.stringify({ wakes: 20, reads: reads.length, shortest_gap_ms: shortestGap(reads), max_in_flight: core.maxInFlight['town.next'] }));
    expect(reads.length).toBeGreaterThan(0);
    expect(reads.length).toBeLessThan(20);
    expect(core.maxInFlight['town.next']).toBe(1);
    expect(busiestWindow(reads, 1000)).toBeLessThanOrEqual(2);
    // the bridge's own hop jitters a little
    expect(shortestGap(reads)).toBeGreaterThanOrEqual(PULL_GAP_MS - 60);
  });

  test('at rest: two reads a minute at most, no frame asked for or drawn, under 1% CPU', async ({ page, core, browserName }) => {
    test.setTimeout(REST_MS + 120_000);
    const errors = await open(page);
    // the opening flight lands, then two seconds pass
    await untilQuiet(page);
    const disk0 = await diskNow(page, core);
    const counter = await restCounter(page);
    const cpu = await cpuMeter(page, browserName);
    const from = Date.now();
    await page.waitForTimeout(REST_MS);
    const cpuPct = await cpu.pct();
    const asked = await counter.stop();
    const frames = await framesOver(page, 3000);
    const reads = core.times('town.next', from);
    const restReads = core.log.filter((l) => l.op === 'town.next' && l.at >= from);
    const report = {
      browser: browserName,
      rest_secs: REST_MS / 1000,
      next_calls: reads.length,
      next_busiest_minute: busiestWindow(reads, 60_000),
      next_shortest_gap_ms: reads.length > 1 ? shortestGap(reads) : null,
      next_ops: restReads.map((l) => ({ at_s: +((l.at - from) / 1000).toFixed(1), ops: l.ops })),
      raf_requests: asked.rafRequests,
      tank_steps: tankSteps(restReads, disk0),
      raf_at_s: asked.rafAt.map((t) => +((t - from) / 1000).toFixed(1)),
      draw_calls: asked.drawCalls,
      frames_3s_after: frames,
      cpu_pct: +cpuPct.toFixed(2),
      cpu_source: cpu.source,
      calls: core.calls,
      budget: BUDGET,
    };
    console.log(JSON.stringify(report));
    expect(report.next_busiest_minute).toBeLessThanOrEqual(BUDGET.nextPerMinute);
    // the safety read, and nothing more
    expect(reads.length).toBeGreaterThanOrEqual(1);
    // nothing but a real change to what is drawn asks for a frame: the water tower stepping with the host's disk
    expect(asked.rafRequests).toBe(BUDGET.restRafRequests + report.tank_steps);
    if (!report.tank_steps) expect(asked.drawCalls).toBe(BUDGET.restDrawCalls);
    expect(frames).toBe(BUDGET.restFrames);
    expect(cpuPct).toBeLessThan(BUDGET.restCpuPct);
    expect(errors).toEqual([]);
  });

  test.describe('a quiet town', () => {
    test.use({ quietTown: true });

    test('the minute turns: nothing but the live disk figure, the top bar follows, no frame', async ({ page, core }) => {
      test.setTimeout(150_000);
      const errors = await open(page);
      await untilQuiet(page);
      // nothing is written and the core sends no clock: a read just after the minute turns carries nothing
      const toMinute = () => 60_000 - (Date.now() % 60_000);
      if (toMinute() < 5_000) await page.waitForTimeout(toMinute() + 1_000);
      await page.waitForTimeout(toMinute() - 3_000);
      const disk0 = await diskNow(page, core);
      const counter = await restCounter(page);
      const from = Date.now();
      await page.waitForTimeout(toMinute() + 1_000);
      const turned = Date.now();
      await core.wakePage();
      await expect.poll(() => core.log.filter((l) => l.op === 'town.next' && l.at >= turned && l.answeredAt).length, { timeout: WOKEN_MS }).toBeGreaterThanOrEqual(1);
      await page.waitForTimeout(2_000);
      const asked = await counter.stop();
      const reads = core.log.filter((l) => l.op === 'town.next' && l.at >= from);
      const ops = reads.flatMap((l) => l.ops ?? []);
      const steps = tankSteps(reads, disk0);
      console.log(JSON.stringify({ minute_turn_ops: ops, raf_requests: asked.rafRequests, draw_calls: asked.drawCalls, tank_steps: steps }));
      // the host's free disk is the one live figure; the minute itself sends nothing
      expect(ops.filter((o) => o !== 'sum:disk_free_gb')).toEqual([]);
      await topBarIsCore(page, core);
      expect(asked.rafRequests).toBe(steps);
      if (!steps) expect(asked.drawCalls).toBe(0);
      expect(errors).toEqual([]);
    });
  });

  test('hidden: no reads at all, wakes or not; shown again, one read at once', async ({ page, core }) => {
    test.setTimeout(SAFETY_MS + 120_000);
    await open(page);
    await untilQuiet(page);
    await setHidden(page, true);
    const from = Date.now();
    const ended = await core.poke('helper_end');
    expect(await core.wake()).toBe(true);
    await page.waitForTimeout(SAFETY_MS + 5_000);
    expect(core.times('town.next', from)).toEqual([]);
    const shown = Date.now();
    await setHidden(page, false);
    await expect.poll(() => core.times('town.next', shown).length, { timeout: WOKEN_MS }).toBeGreaterThanOrEqual(1);
    await expect(residentRow(page, ended.resident!)).toHaveAttribute('aria-label', /parked/, { timeout: WOKEN_MS });
  });
});

// `OFFICE_RECORD_CORE=1` records the core's own JSON for the contract test (src/town/contract.test.ts): a snapshot,
// a delta after one poke of each kind, and the answer when nothing changed.
test('records the core JSON for the contract test', async ({ core }) => {
  test.skip(!process.env.OFFICE_RECORD_CORE, 'set OFFICE_RECORD_CORE=1 to record');
  const dir = new URL('../test/core/', import.meta.url);
  mkdirSync(dir, { recursive: true });
  const save = (name: string, v: unknown) => writeFileSync(new URL(name, dir), `${JSON.stringify(v, null, 2)}\n`);
  const snap = await core.call<TownSnapshot>('town.snapshot');
  const whole = JSON.stringify(snap).length;
  save('snapshot.json', whole > 300_000 ? { ...snap, residents: snap.residents.slice(0, 30) } : snap);
  for (const kind of ['status', 'helper_end', 'repo_leave', 'ship'] as const) await core.poke(kind);
  const delta = await core.call<TownDelta>('town.next', { cursor: snap.cursor });
  const kinds = new Set(delta.ops.map((o) => o.op));
  for (const k of ['res~', 'res-', 'dist-', 'dist']) expect(kinds, `the delta carries ${k}`).toContain(k);
  save('delta.json', delta);
  const empty = await core.call<TownDelta>('town.next', { cursor: delta.cursor });
  expect(empty.ops).toEqual([]);
  save('empty.json', empty);
  console.log(JSON.stringify({ snapshot_bytes: whole, trimmed: whole > 300_000, delta_ops: [...kinds] }));
});
