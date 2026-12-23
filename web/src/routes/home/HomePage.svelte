<script lang="ts">
  import type { Now } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText } from '../../lib/format';
  import { ui } from '../../lib/ui.svelte';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import Strips from './Strips.svelte';
  import AtRisk from './AtRisk.svelte';
  import ProgressRow from '../shared/ProgressRow.svelte';
  import { link, workPath } from '../../lib/router.svelte';

  // The quiet one screen (LOOM-493, the audit's section F): what needs you, what is at risk, what shipped since you
  // last looked, and how each plan stands. Sessions, stopped agents and unreachable sessions live on Agents.
  let now = $state<Now | null>(null);
  const load = () => api.now().then((n) => (now = n), () => {});
  $effect(() => {
    void live.home?.seq;
    void load();
  });
  void live.start();

  const NEEDS_SHOWN = 5;
  const cards = $derived(now?.cards ?? []);
  const rest = $derived((now?.needs.count ?? 0) - Math.min(NEEDS_SHOWN, cards.length));
  const home = $derived(live.home);
  const checkedAt = $derived(home?.truth_at ? Date.parse(home.truth_at) : null);
  const checkOld = $derived(checkedAt !== null && clock.now - checkedAt > 30 * 60_000);
  const m = $derived(home?.machine);
  const machine = $derived.by(() => {
    if (!m) return '';
    const gb = m.disk_free_bytes === null ? null : m.disk_free_bytes / 1e9;
    const bad = m.health?.checks.filter((c) => !c.ok).map((c) => c.name) ?? [];
    if (gb !== null && gb < 12) return `Disk low: ${gb.toFixed(1)} GB free`;
    return bad.length ? `Machine busy: ${bad.join(', ')}` : 'Machine OK';
  });
  const synced = $derived(home?.sync.ok_at ? `GitHub data ${agoText(home.sync.ok_at, clock.now)}` : 'GitHub not synced yet');
  const unreachable = $derived((home?.reach?.unreachable.length ?? 0) + (home?.reach?.not_answering.length ?? 0));
  const stopped = $derived(home?.live.attention.length ?? 0);
  /** Who carries what, overloaded first, then by how much each works on. */
  const carriers = $derived(
    [...(home?.load?.sessions ?? []), ...(home?.load?.people ?? [])].sort(
      (a, b) => Number(b.over) - Number(a.over) || b.open.length - a.open.length || a.name.localeCompare(b.name),
    ),
  );
</script>

<main class="page" data-page="home">
  <PageHeader title="Home" icon="home">
    <button class="btn small ghost" onclick={() => (ui.palette = true)}><Icon name="search" size={13} />Jump to<kbd>⌘K</kbd></button>
    <button class="btn primary small" onclick={() => (ui.create = { state: 'todo' })}><Icon name="plus" size={13} />New<kbd>C</kbd></button>
  </PageHeader>
  <div class="home">
    {#if home}
      {#if home.truth && checkedAt !== null}
        <p class="truth" class:old={checkOld} data-truth>
          Board checked {agoText(home.truth_at ?? '', clock.now)} ·
          {#if /quiet 3\+ days/.test(home.truth)}<a href="/board?quick=quiet" onclick={link} data-quiet-link>{home.truth}</a>{:else}{home.truth}{/if}{#if checkOld} · the check is late{/if}
        </p>
      {/if}
      <Strips home={home} alertsOnly />
      <section class="block" aria-labelledby="needs-h">
        <header>
          <h2 id="needs-h">Needs you</h2>
          {#if now?.needs.count}<span class="count hot">{now.needs.count}</span>{/if}
          <a class="open" href="/now" onclick={link}>Answer</a>
        </header>
        {#if now === null}
          <div class="skeleton" style:height="48px"></div>
        {:else if !now.needs.count}
          <p class="quiet">Nothing waits on you.</p>
        {:else}
          <ul class="rows">
            {#each cards.slice(0, NEEDS_SHOWN) as c (c.id)}
              <li>
                <a class="row" href="/now" onclick={link} data-need={c.id}>
                  <span class="title">{c.headline || c.what}</span>
                  {#if c.work}<span class="meta">about {c.work.id} {c.work.title}</span>{/if}
                  <span class="meta">from {c.asker}</span>
                  {#if c.liveness}<span class="meta warn">asker gone</span>{/if}
                </a>
              </li>
            {/each}
          </ul>
          {#if rest > 0}<a href="/now" onclick={link} class="more">{rest} more: reviews, messages or answers that disagree</a>{/if}
        {/if}
      </section>
      <AtRisk limit={6} />
      <section class="block" aria-labelledby="shipped-h">
        <header>
          <h2 id="shipped-h">Shipped since you last looked</h2>
          {#if home.shipped?.length}<span class="count">{home.shipped.length}</span>{/if}
        </header>
        {#if home.shipped?.length}
          <ul class="rows">
            {#each home.shipped as s (s.work.id)}
              <li>
                <a class="row" href={workPath(s.work.id)} onclick={link}>
                  <span class="title">{s.work.title}</span>
                  {#if s.unverified}<span class="chip warning">no QA proof</span>{/if}
                  <span class="meta">{agoText(s.at, clock.now)}</span>
                </a>
              </li>
            {/each}
          </ul>
        {:else}
          <p class="quiet">Nothing new in production since you last looked.</p>
        {/if}
      </section>
      <section class="block" aria-labelledby="plans-h">
        <header><h2 id="plans-h">Epics</h2><a class="open" href="/roadmap" onclick={link}>Roadmap</a></header>
        {#if home.epics?.length}
          <div class="epics">{#each home.epics as row (row.work.id)}<ProgressRow {row} />{/each}</div>
        {:else}
          <p class="quiet">No epic is on now.</p>
        {/if}
      </section>
      {#if home.load && (home.load.people.length || home.load.sessions.length)}
        <section class="block" aria-labelledby="load-h" data-load>
          <header>
            <h2 id="load-h">Who carries what</h2>
            <span class="meta">Flagged above {home.load.max_items} open items</span>
          </header>
          <ul class="rows load">
            {#each carriers as l (`${l.holder}:${l.id}`)}
              <li>
                <a class="row" href={l.holder === 'session' ? `/board?session=${encodeURIComponent(l.id)}` : `/board?person=${encodeURIComponent(l.id)}`} onclick={link} data-holder={l.name}>
                  <span class="title">
                    {l.name}{#if l.over}&nbsp;<span class="chip warning">Overloaded</span>{/if}
                    <span class="meta">&nbsp;·&nbsp;{l.holder === 'session' ? 'agent' : 'person'}</span>
                  </span>
                  <span class="meta">{l.open.length + (l.tickets?.length ?? 0)} open</span>
                  {#if l.critical.length}<span class="meta">{l.critical.length} urgent or blocked</span>{/if}
                  {#if l.reviews}<span class="meta">{l.reviews} waiting on {l.holder === 'person' ? 'them' : 'review'}</span>{/if}
                  {#if l.shipped_week.length}<span class="meta">{l.shipped_week.length} reached prod this week</span>{/if}
                  {#if l.accountable}<span class="meta">accountable for {l.accountable}</span>{/if}
                </a>
              </li>
            {/each}
          </ul>
        </section>
      {/if}
      <footer class="system" data-machine>
        <span>{machine}</span><span>·</span><span>{synced}</span>
        {#if home.needs_me.system?.length}<span>·</span><span>{home.needs_me.system.length} loom notices, nothing to do</span>{/if}
        {#if stopped || unreachable}
          <span>·</span><a href="/agents" onclick={link}>{[stopped ? `${stopped} stopped agent${stopped === 1 ? '' : 's'}` : '', unreachable ? `${unreachable} session${unreachable === 1 ? '' : 's'} not reachable` : ''].filter(Boolean).join(', ')}</a>
        {/if}
        <span>·</span><a href="/feed" onclick={link}>Everything that happened</a>
      </footer>
    {:else if live.homeError}
      <p class="stale" role="alert">Home couldn't load: {live.homeError}</p>
    {:else}
      {#each [60, 160, 120] as h, i (i)}<div class="skeleton" style:height="{h}px"></div>{/each}
    {/if}
  </div>
</main>

<style>
  .home {
    display: grid;
    gap: var(--s5);
    max-width: 1080px;
    padding: var(--s4) var(--s6) var(--s6);
    min-width: 0;
  }
  .home > :global(.block) {
    display: grid;
    gap: var(--s1);
    min-width: 0;
  }
  .home :global(.block > header) {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    flex-wrap: wrap;
    padding-bottom: var(--s1);
    border-bottom: 1px solid var(--line);
  }
  .home :global(.block h2) {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .truth {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .truth.old {
    color: var(--warning-ink);
  }
  .open {
    margin-left: auto;
    font-size: var(--text-sm);
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    min-width: 0;
  }
  .row {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    min-height: var(--row);
    padding: 6px var(--s2);
    border-radius: var(--radius);
    color: inherit;
    text-decoration: none;
    flex-wrap: wrap;
  }
  .row:hover {
    background: var(--surface-hover);
  }
  .row:focus-visible {
    outline: 2px solid var(--accent);
  }
  .title {
    flex: 1 1 280px;
    min-width: 0;
    font-weight: 500;
  }
  .meta {
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .meta.warn {
    color: var(--amber-ink);
  }
  .chip {
    font-size: var(--text-xs);
    font-weight: 600;
    padding: 1px 6px;
    border-radius: var(--radius);
    white-space: nowrap;
  }
  .chip.warning {
    color: var(--warning-ink);
    background: var(--amber-soft);
  }
  .count {
    font-weight: 600;
  }
  .hot {
    color: var(--warning-ink);
  }
  .quiet {
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .more {
    font-size: var(--text-sm);
  }
  .system {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    font-size: var(--text-sm);
    color: var(--text-2);
    padding-top: var(--s2);
    border-top: 1px solid var(--line);
  }
  .epics > :global(.prow + .prow) {
    border-top: 1px solid var(--line);
  }
  .skeleton {
    border-radius: var(--radius);
    background: var(--control-bg);
  }
  .stale {
    margin: 0;
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    color: var(--amber-ink);
    background: var(--amber-soft);
  }
  @media (max-width: 720px) {
    .home {
      padding: var(--s3) var(--s4) var(--s5);
      gap: var(--s4);
    }
  }
</style>
