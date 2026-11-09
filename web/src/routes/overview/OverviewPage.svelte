<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { human, prName, safeUrl } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { link, workPath } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import { ui } from '../../lib/ui.svelte';
  import type { Event, Overview, ShipPr, Stage } from '../../lib/types';
  import { STAGE_LABEL } from '../../lib/stages';
  import PageHeader from '../../shell/PageHeader.svelte';
  import EventIcon from '../shared/EventIcon.svelte';
  import AtRisk from '../home/AtRisk.svelte';
  import EpicProgress from '../roadmap/EpicProgress.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import { repoName } from '../home/words';

  /** The owner's week at a glance, all from recorded events: what moved, what is stuck, what ships next, and
   *  how each epic stands. */
  onMount(() => {
    void live.start();
    void load();
  });

  let view = $state<Overview | null>(null);
  let error = $state<string | null>(null);
  async function load() {
    try {
      view = await api.overview();
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  const later = throttle(() => void load(), 1000);
  $effect(() => {
    const e = live.lastEvent;
    if (e && /^(work|pr|release|install|run\.started|evidence)/.test(e.type)) later();
  });

  const MOVES = new Set(['work.stage_changed', 'work.state_changed', 'pr.merged', 'release.recorded', 'work.created', 'work.cancelled']);
  const localDay = (ts: string) => new Date(ts).toDateString();
  const today = $derived(view ? localDay(view.at) : '');
  const moved = $derived((view?.moved ?? []).filter((e) => MOVES.has(e.type)));
  const days = $derived([
    { label: 'Today', events: moved.filter((e) => localDay(e.ts) === today) },
    { label: 'Earlier this week', events: moved.filter((e) => localDay(e.ts) !== today) },
  ]);
  const waitingOnYou = $derived((live.home?.needs_me.decisions.length ?? 0) + (live.home?.needs_me.reviews.length ?? 0));
  const tiles = $derived([
    { label: 'Shipped', sub: 'items first in prod, this week', n: view?.counts.shipped ?? 0 },
    { label: 'Merged', sub: 'PRs, this week', n: view?.counts.merged ?? 0 },
    { label: 'Released', sub: 'prod releases, this week', n: view?.counts.released ?? 0 },
    { label: 'Waiting on you', sub: 'decisions and reviews', n: waitingOnYou, href: '/needs' },
  ]);

  /** One plain line per move: the item and what happened to it. */
  function line(e: Event): string {
    const d = e.data ?? {};
    switch (e.type) {
      case 'work.state_changed':
        return `→ ${human(String(d.to ?? ''))}`;
      case 'work.stage_changed':
        return `→ ${STAGE_LABEL[d.to as Stage] ?? String(d.to ?? '')}`;
      case 'work.created':
        return `created by ${e.actor_id}`;
      case 'work.cancelled':
        return `cancelled${d.reason ? `: ${String(d.reason)}` : ''}`;
      case 'pr.merged':
        return `${repoName(prName(e.subject))} merged`;
      default:
        return `Release ${e.subject ?? ''} recorded`;
    }
  }
  const merged = (s: ShipPr[]) => s.slice(0, 5);
  const when = (ts: string, today: boolean) =>
    today ? new Date(ts).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false }) : new Date(ts).toLocaleDateString([], { weekday: 'short' });
  const SHOWN = 10;
  let all = $state<Record<string, boolean>>({});
</script>

<main class="page" data-page="overview">
  <PageHeader title="Overview" icon="view" sub="what moved, what is stuck, what ships next" />

  {#if error}
    <p class="err" role="alert">Could not read the overview: {error}</p>
  {:else if !view}
    <div class="body" aria-busy="true"><span class="skeleton"></span><span class="skeleton"></span></div>
  {:else}
    <div class="body">
      <ul class="tiles" aria-label="This week">
        {#each tiles as t (t.label)}
          <li class="tile">
            {#if t.href}<a href={t.href} onclick={link} class="n">{t.n}</a>{:else}<span class="n">{t.n}</span>{/if}
            <span class="tl">{t.label}</span>
            <span class="ts">{t.sub}</span>
          </li>
        {/each}
      </ul>

      <section class="block" aria-labelledby="moved-h">
        <header><h2 id="moved-h">Moved</h2><span class="count">{moved.length}</span><span class="muted">stage changes, merges, releases, new and cancelled items</span></header>
        {#each days as d (d.label)}
          <h3>{d.label}<span class="count">{d.events.length}</span></h3>
          {#if d.events.length}
            <ol class="moves">
              {#each all[d.label] ? d.events : d.events.slice(0, SHOWN) as e (e.seq)}
                {@const w = e.work_id ? view.works[e.work_id] : undefined}
                <li>
                  <EventIcon type={e.type} />
                  <time class="muted" datetime={e.ts} title={e.ts}>{when(e.ts, d.label === 'Today')}</time>
                  {#if w}
                    <StatusIcon state={w.state} />
                    <a class="mono id" href={workPath(w.id)} onclick={(ev) => (ev.preventDefault(), ui.openPeek(w.id))}>{w.id}</a>
                    <span class="title">{w.title}</span>
                  {/if}
                  <span class="what">{line(e)}</span>
                </li>
              {/each}
            </ol>
            {#if d.events.length > SHOWN && !all[d.label]}
              <button class="btn ghost small more" onclick={() => (all[d.label] = true)}>Show {d.events.length - SHOWN} more</button>
            {/if}
          {:else}
            <p class="empty">Nothing moved{d.label === 'Today' ? ' yet today' : ''}.</p>
          {/if}
        {/each}
      </section>

      <AtRisk />

      <section class="block" aria-labelledby="ships-h">
        <header><h2 id="ships-h">Ships next</h2><span class="muted">merged since each service's last prod tag, done but not released, ready to merge</span></header>
        <div class="ships">
          {#each view.ships.services.filter((s) => s.merged.length) as s (s.key)}
            <div class="svc">
              <h3>{s.key}<span class="muted"> · {s.tag ?? 'no release yet'} · {s.merged.length} merged since</span></h3>
              <ul>
                {#each merged(s.merged) as m (m.pr.url)}
                  <li>
                    <a class="mono" href={safeUrl(m.pr.url)} target="_blank" rel="noopener noreferrer">{prName(m.pr.url)}</a>
                    <span class="title">{m.work ? `${m.work.id} ${m.work.title}` : (m.pr.title ?? '')}</span>
                  </li>
                {/each}
                {#if s.merged.length > 5}<li class="muted">+{s.merged.length - 5} more on <a href="/releases" onclick={link}>Releases</a></li>{/if}
              </ul>
            </div>
          {/each}
          {#if view.ships.done_unreleased.length}
            <div class="svc">
              <h3>Done, not released<span class="muted"> · {view.ships.done_unreleased.length}</span></h3>
              <ul>
                {#each view.ships.done_unreleased.slice(0, 5) as w (w.id)}
                  <li><a class="mono" href={workPath(w.id)} onclick={link}>{w.id}</a><span class="title">{w.title}</span></li>
                {/each}
              </ul>
            </div>
          {/if}
          {#if view.ships.ready_to_merge.length}
            <div class="svc">
              <h3>Ready to merge<span class="muted"> · {view.ships.ready_to_merge.length}</span></h3>
              <ul>
                {#each view.ships.ready_to_merge as m (m.pr.url)}
                  <li>
                    <a class="mono" href={safeUrl(m.pr.url)} target="_blank" rel="noopener noreferrer">{prName(m.pr.url)}</a>
                    <span class="title">{m.work ? `${m.work.id} ${m.work.title}` : ''}</span>
                  </li>
                {/each}
              </ul>
            </div>
          {/if}
          {#if !view.ships.services.some((s) => s.merged.length) && !view.ships.done_unreleased.length && !view.ships.ready_to_merge.length}
            <p class="empty">Nothing waiting for prod: no merges since the last tags.</p>
          {/if}
        </div>
      </section>

      <section class="block" aria-labelledby="epics-h">
        <header><h2 id="epics-h">Epics</h2><span class="count">{view.epics.length}</span><a class="muted" href="/roadmap" onclick={link}>Roadmap</a></header>
        {#if view.epics.length}
          <ul class="epics">
            {#each view.epics as e (e.card.id)}
              <li>
                <StatusIcon state={e.card.state} />
                <a class="mono id" href={workPath(e.card.id)} onclick={link}>{e.card.id}</a>
                <span class="title">{e.card.title}</span>
                <span class="hz chip">{e.card.horizon}</span>
                <span class="prog"><EpicProgress progress={e.progress} /></span>
              </li>
            {/each}
          </ul>
        {:else}
          <p class="empty">No epics yet. A top-level item with sub-items is one.</p>
        {/if}
      </section>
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
  .tiles {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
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
  }
  .n {
    font-size: var(--text-xl);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    color: var(--text);
  }
  a.n:hover {
    color: var(--accent-ink);
  }
  .tl {
    font-weight: 500;
  }
  .ts {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  /* AtRisk is a block too, so its header takes these rules as Home's does. */
  .body > :global(.block) {
    display: grid;
    gap: var(--s2);
    min-width: 0;
  }
  .body :global(.block > header) {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    flex-wrap: wrap;
    padding-bottom: var(--s2);
    border-bottom: 1px solid var(--line);
  }
  .body :global(.block h2) {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .body :global(.block > header .muted) {
    font-size: var(--text-sm);
    color: var(--text-3);
  }
  h3 {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    margin: var(--s2) 0 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-2);
  }
  .count {
    color: var(--text-3);
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .muted {
    color: var(--text-3);
    font-weight: 400;
  }
  ol,
  ul {
    display: grid;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 30px;
    min-width: 0;
    font-size: var(--text-sm);
  }
  .more {
    justify-self: start;
  }
  time {
    flex: none;
    width: 44px;
    white-space: nowrap;
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .id,
  .svc a {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .what {
    flex: none;
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .ships {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
    gap: var(--s4);
  }
  .svc {
    display: grid;
    align-content: start;
    gap: 2px;
    min-width: 0;
  }
  .svc h3 {
    margin: 0 0 2px;
  }
  .epics li {
    min-height: 40px;
    border-bottom: 1px solid var(--line);
  }
  .hz {
    flex: none;
  }
  .prog {
    flex: none;
    width: 340px;
  }
  .empty {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .skeleton {
    display: block;
    height: 80px;
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .tiles {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .what {
      max-width: 40%;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .epics li {
      flex-wrap: wrap;
      padding: var(--s2) 0;
    }
    .prog {
      width: 100%;
    }
    .hz,
    .body :global(.block > header .muted) {
      display: none;
    }
  }
</style>
