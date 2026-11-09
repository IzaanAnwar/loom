<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { link, workPath } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import type { ClassRow, Learning } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';

  /** What loom learns from its data: what got past merge and what was caught, the mistake classes and how each is
   *  made impossible, the guards that keep stopping calls, flaky tests, and how often review findings hold up. */
  let view = $state<Learning | null>(null);
  let error = $state<string | null>(null);
  async function load() {
    try {
      view = await api.learning();
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  onMount(() => {
    void live.start();
    void load();
  });
  const later = throttle(() => void load(), 2000);
  $effect(() => {
    const e = live.lastEvent;
    if (e && /^(mistake|mistake_class|finding|flake)\./.test(e.type)) later();
  });

  const weekLabel = (ts: string) => new Date(ts).toLocaleDateString([], { day: 'numeric', month: 'short', timeZone: 'UTC' });
  const thisWeek = $derived(view?.weeks.at(-1));
  const maxWeek = $derived(Math.max(1, ...(view?.weeks ?? []).map((w) => Math.max(w.escaped, w.caught))));
  const openClasses = $derived((view?.classes ?? []).filter((c) => c.status === 'open'));
  const leaks = $derived((view?.classes ?? []).reduce((n, c) => n + c.leaks.length, 0));
  const missing = $derived((view?.guards ?? []).filter((g) => g.missing_lever).length);
  const openFlakes = $derived((view?.flakes ?? []).filter((f) => f.status !== 'fixed').length);
  const level = (c: ClassRow) => (c.level === 'none' ? 'unenforced' : c.level);
  const short = (url: string) => url.replace('https://github.com/', '').replace('/pull/', '#').replace(/^[^/]+\//, '');
  const pct = (r: number | null) => (r === null ? '–' : `${Math.round(r * 100)}%`);
</script>

<main class="page" data-page="learning">
  <PageHeader title="Learning" icon="insights" sub="what got through, what was caught, and what is now impossible" />

  {#if error}
    <p class="err" role="alert">Could not read learning: {error}</p>
  {:else if !view}
    <div class="body" aria-busy="true"><span class="skeleton"></span></div>
  {:else}
    <div class="body">
      <section class="block" aria-labelledby="weeks-h">
        <header><h2 id="weeks-h">Escaped and caught</h2><span class="muted">mistakes that aren't guard hits, observed and human, per week (UTC)</span></header>
        <ul class="tiles">
          <li class="tile"><span class="n esc">{thisWeek?.escaped ?? 0}</span><span class="tl">Escaped this week</span><span class="ts">got past merge</span></li>
          <li class="tile"><span class="n">{thisWeek?.caught ?? 0}</span><span class="tl">Caught this week</span><span class="ts">before merge</span></li>
          <li class="tile"><span class="n">{openClasses.length}</span><span class="tl">Open classes</span><span class="ts">not made impossible yet</span></li>
          <li class="tile"><span class="n" class:esc={leaks > 0}>{leaks}</span><span class="tl">Leaks</span><span class="ts">a check existed and missed</span></li>
          <li class="tile"><span class="n">{missing}</span><span class="tl">Missing levers</span><span class="ts">guards hit 5+ times in 7 days</span></li>
          <li class="tile"><span class="n">{openFlakes}</span><span class="tl">Flaky tests</span><span class="ts">open or quarantined</span></li>
        </ul>
        <div class="chart" role="img" aria-label="Escaped and caught per week: {view.weeks.map((w) => `${weekLabel(w.start)} ${w.escaped} escaped, ${w.caught} caught`).join('; ')}">
          {#each view.weeks as w, i (w.start)}
            <div class="col" class:now={i === view.weeks.length - 1}>
              <div class="bars">
                <span class="bar esc" style="height: {(w.escaped / maxWeek) * 100}%" title="{w.escaped} escaped"></span>
                <span class="bar caught" style="height: {(w.caught / maxWeek) * 100}%" title="{w.caught} caught"></span>
              </div>
              <span class="wk">{weekLabel(w.start)}</span>
              <span class="nums">{w.escaped} / {w.caught}</span>
            </div>
          {/each}
        </div>
        <p class="legend"><span class="key esc"></span>escaped <span class="key caught"></span>caught before merge</p>
      </section>

      <section class="block" aria-labelledby="layers-h">
        <header><h2 id="layers-h">Layers</h2><span class="muted">where each mistake was caught, earliest layer first; a leak should have been caught at that layer</span></header>
        <div class="scroll">
          <table>
            <thead><tr><th scope="col">Layer</th>{#each view.weeks as w, i (w.start)}<th scope="col" class="num wkc" class:old={i < view.weeks.length - 4}>{weekLabel(w.start)}</th>{/each}<th scope="col" class="num">Total</th><th scope="col">Leaks</th></tr></thead>
            <tbody>
              {#each view.layers as l (l.id)}
                <tr class:unplaced={l.id === 'unplaced'}>
                  <th scope="row">{l.name}</th>
                  {#each l.caught as n, i (i)}<td class="num wkc" class:old={i < l.caught.length - 4}>{l.missing ? '–' : n || '·'}</td>{/each}
                  <td class="num">{#if l.missing}<span class="chip warning" title="No result recorded at this layer yet: missing, not a clean zero">missing</span>{:else}{l.total}{/if}</td>
                  <td>{#if l.leaks.length}<span class="chip critical" title={l.leaks.join(', ')}>{l.leaks.length} leaked</span>{:else}<span class="muted">–</span>{/if}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </section>

      <section class="block" aria-labelledby="classes-h">
        <header><h2 id="classes-h">Mistake classes</h2><span class="muted">the same failure twice is a class; fix it at the highest level that works</span></header>
        {#if view.classes.length}
          <div class="scroll">
            <table>
              <thead><tr><th scope="col">Class</th><th scope="col">Repo</th><th scope="col">Enforced</th><th scope="col" class="num">Escaped</th><th scope="col" class="num">Caught</th><th scope="col">Leaks</th><th scope="col">Item</th><th scope="col">Last seen</th></tr></thead>
              <tbody>
                {#each view.classes as c (c.id)}
                  <tr>
                    <th scope="row"><span class="cls"><span class="mono">{c.id}</span><span class="title">{c.title}</span></span></th>
                    <td class="muted">{c.repo ?? 'any'}</td>
                    <td><span class="chip" class:ok={c.status === 'enforced'} class:warning={c.status === 'open' && c.leaks.length > 0}>{level(c)}</span>{#if c.enforcement_ref}<span class="ref mono" title={c.enforcement_ref}>{c.enforcement_ref}</span>{/if}</td>
                    <td class="num" class:esc={c.escaped > 0}>{c.escaped}</td>
                    <td class="num">{c.caught}</td>
                    <td>{#if c.leaks.length}<span class="chip critical">{c.leaks.length} leaked</span> <span class="muted">needs {c.min_level}+</span>{:else}<span class="muted">–</span>{/if}</td>
                    <td>{#if c.work_id}<a class="mono" href={workPath(c.work_id)} onclick={link}>{c.work_id}</a>{:else}<span class="muted">–</span>{/if}</td>
                    <td class="muted">{c.last_seen ? ago(c.last_seen, clock.now) : '–'}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {:else}
          <p class="empty">No classes yet. Put a mistake in one with <code>loom mistake note MK-n --new-class "&lt;title&gt;"</code>.</p>
        {/if}
      </section>

      <section class="block" aria-labelledby="guards-h">
        <header><h2 id="guards-h">Guards</h2><span class="muted">calls a guard, hook or permission stopped: not mistakes, but a guard that keeps tripping means a supported path is missing</span></header>
        {#if view.guards.length}
          <div class="scroll">
            <table>
              <thead><tr><th scope="col">Guard</th><th scope="col" class="num">Hits</th><th scope="col" class="num">7 days</th><th scope="col">Supported path</th><th scope="col">Last</th></tr></thead>
              <tbody>
                {#each view.guards.slice(0, 12) as g (g.key)}
                  <tr>
                    <th scope="row" class="guard" title={g.key}>{g.key}</th>
                    <td class="num">{g.hits}</td>
                    <td class="num">{g.recent}</td>
                    <td>{#if g.lever}<span class="chip ok">{g.lever}</span>{:else if g.missing_lever}<span class="chip warning">missing: build the lever</span>{:else}<span class="muted">none recorded</span>{/if}</td>
                    <td class="muted">{ago(g.last_at, clock.now)}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {:else}
          <p class="empty">No guard has stopped a call.</p>
        {/if}
      </section>

      <div class="pair">
        <section class="block" aria-labelledby="flakes-h">
          <header><h2 id="flakes-h">Flaky tests</h2><span class="muted">failed, then passed on a rerun of the same commit</span></header>
          {#if view.flakes.length}
            <ul class="rows">
              {#each view.flakes as f (f.id)}
                <li>
                  <span class="mono">{f.id}</span>
                  <span class="what"><span class="test" title={f.test}>{f.test}</span><span class="muted">{f.repo}{f.fix_ref ? ` · fixed by ${f.fix_ref}` : f.quarantine_ref ? ` · quarantined by ${f.quarantine_ref}` : ''}</span></span>
                  <span class="chip" class:ok={f.status === 'fixed'} class:warning={f.status === 'open'}>{f.hits.length}× {f.status}</span>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="empty">No flaky tests recorded.</p>
          {/if}
        </section>

        <section class="block" aria-labelledby="reviews-h">
          <header><h2 id="reviews-h">Reviews</h2><span class="muted">a finding blocks only when a rerun proves it</span></header>
          <dl class="facts">
            <dt>Findings</dt><dd>{view.reviews.findings}{#if view.reviews.downgraded} · {view.reviews.downgraded} asked as blockers without a repro, kept as nits{/if}</dd>
            {#if view.reviews.by_outcome.length}<dt>Outcomes</dt><dd>{view.reviews.by_outcome.map((c) => `${c.key.replace('_', ' ')} ${c.n}`).join(' · ')}</dd>{/if}
            <dt>False blockers</dt>
            <dd>
              {#if view.reviews.by_reviewer.length}
                {#each view.reviews.by_reviewer as r (r.reviewer)}<span class="rate">{r.reviewer}: {pct(r.false_blocker_rate)} <span class="muted">({r.unproven} of {r.blockers} unproven)</span></span>{/each}
              {:else}<span class="muted">no blocker settled by a rerun yet</span>{/if}
            </dd>
            <dt>Reviews missed it</dt>
            <dd>
              {view.reviews.missed.length} of {view.reviews.escaped_with_pr} escaped code defects with a known PR
              {#each view.reviews.missed as m (m.mistake_id)}<span class="miss mono">{m.mistake_id} · {short(m.pr_url)}{m.head ? ` @ ${m.head.slice(0, 7)}` : ''}</span>{/each}
            </dd>
          </dl>
        </section>
      </div>

      {#if view.areas.length}
        <section class="block" aria-labelledby="areas-h">
          <header><h2 id="areas-h">By area</h2><span class="muted">the last 30 days, as briefs quote it</span></header>
          <ul class="lines">{#each view.areas as a (`${a.repo}/${a.area}`)}<li>{a.line}</li>{/each}</ul>
        </section>
      {/if}
    </div>
  {/if}
</main>

<style>
  .page {
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }
  .body {
    display: grid;
    align-content: start;
    gap: var(--s6);
    padding: var(--s4) var(--s6) var(--s8);
    max-width: 1100px;
    min-width: 0;
  }
  .err {
    margin: var(--s4) var(--s6);
    color: var(--red-ink);
  }
  .block {
    display: grid;
    align-content: start;
    gap: var(--s2);
    min-width: 0;
  }
  .block > header {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    flex-wrap: wrap;
    padding-bottom: var(--s2);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .muted {
    color: var(--text-2);
    font-size: var(--text-sm);
    font-weight: 400;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(6, minmax(0, 1fr));
    gap: var(--s3);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .tile {
    display: grid;
    gap: 2px;
    padding: var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    min-width: 0;
  }
  .n {
    font-size: var(--text-xl);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .tl {
    font-weight: 500;
  }
  .ts {
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .esc {
    color: var(--red-ink);
  }
  .chart {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: minmax(0, 1fr);
    gap: var(--s2);
    height: 140px;
    padding-top: var(--s3);
  }
  .col {
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto auto;
    gap: 2px;
    min-width: 0;
    text-align: center;
  }
  .bars {
    display: flex;
    align-items: flex-end;
    justify-content: center;
    gap: 3px;
    border-bottom: 1px solid var(--line);
  }
  .bar {
    width: min(14px, 40%);
    min-height: 1px;
    border-radius: 2px 2px 0 0;
  }
  .bar.esc,
  .key.esc {
    background: var(--red);
  }
  .bar.caught,
  .key.caught {
    background: var(--g6);
  }
  .wk,
  .nums {
    font-size: var(--text-xs);
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .now .wk {
    color: var(--text);
    font-weight: 600;
  }
  .legend {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .key {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 2px;
    margin-left: var(--s2);
  }
  .key:first-child {
    margin-left: 0;
  }
  .scroll {
    overflow-x: auto;
    min-width: 0;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th,
  td {
    padding: 6px var(--s2);
    border-bottom: 1px solid var(--line);
    text-align: left;
    white-space: nowrap;
  }
  thead th {
    color: var(--text-2);
    font-weight: 500;
    font-size: var(--text-xs);
  }
  tbody th {
    font-weight: 500;
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .unplaced th,
  .unplaced td {
    color: var(--text-2);
  }
  .cls {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    max-width: 380px;
  }
  .cls .title,
  .guard {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .guard {
    max-width: 460px;
    font-weight: 400;
  }
  .ref {
    display: inline-block;
    max-width: 180px;
    margin-left: 6px;
    overflow: hidden;
    text-overflow: ellipsis;
    vertical-align: bottom;
    color: var(--text-2);
  }
  .mono {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .pair {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--s6);
  }
  .rows,
  .lines {
    display: grid;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .rows li {
    display: grid;
    grid-template-columns: 3.5rem minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--s2);
    min-height: var(--row);
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .what {
    display: grid;
    min-width: 0;
  }
  .test {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .lines li {
    padding: 6px 0;
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .facts {
    display: grid;
    grid-template-columns: 9rem minmax(0, 1fr);
    gap: 6px var(--s3);
    margin: 0;
    font-size: var(--text-sm);
  }
  dt {
    color: var(--text-2);
  }
  dd {
    display: flex;
    flex-wrap: wrap;
    gap: 4px var(--s2);
    margin: 0;
    min-width: 0;
  }
  .rate,
  .miss {
    display: block;
    width: 100%;
  }
  .empty {
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .skeleton {
    display: block;
    height: 120px;
  }
  @media (max-width: 1000px) {
    .tiles {
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }
    .pair {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .tiles {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .nums,
    .old {
      display: none;
    }
    .cls {
      max-width: 200px;
    }
    .guard {
      max-width: 200px;
    }
    .facts {
      grid-template-columns: minmax(0, 1fr);
    }
    th,
    td {
      padding: 6px 4px;
    }
  }
</style>
