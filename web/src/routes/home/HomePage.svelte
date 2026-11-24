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
  import Today from './Today.svelte';
  import SessionCards from './SessionCards.svelte';
  import NowCard from '../now/NowCard.svelte';
  import AgentLine from './AgentLine.svelte';
  import Reach from '../shared/Reach.svelte';
  import { link } from '../../lib/router.svelte';

  // Mark's manager Home, top to bottom: what needs you, what is on fire, who is working on what, then the week.
  let now = $state<Now | null>(null);
  const load = () => api.now().then((n) => (now = n), () => {});
  $effect(() => {
    void live.home?.seq;
    void load();
  });
  void live.start();

  const NEEDS_SHOWN = 3;
  // What the cards above don't show: the rest of the questions, then reviews, messages and disagreeing answers.
  const shown = $derived(Math.min(NEEDS_SHOWN, now?.cards.length ?? 0));
  const rest = $derived((now?.needs.count ?? 0) - shown);
  const m = $derived(live.home?.machine);
  const machine = $derived.by(() => {
    if (!m) return '';
    const gb = m.disk_free_bytes === null ? null : m.disk_free_bytes / 1e9;
    const bad = m.health?.checks.filter((c) => !c.ok).map((c) => c.name) ?? [];
    if (gb !== null && gb < 12) return `Disk low: ${gb.toFixed(1)} GB free`;
    return bad.length ? `Machine busy: ${bad.join(', ')}` : 'Machine OK';
  });
  const synced = $derived(live.home?.sync.ok_at ? `GitHub data ${agoText(live.home.sync.ok_at, clock.now)}` : 'GitHub not synced yet');
</script>

<main class="page" data-page="home">
  <PageHeader title="Home" icon="home" sub={live.home?.truth ? `Board truth: ${live.home.truth}` : undefined}>
    <button class="btn small ghost" onclick={() => (ui.palette = true)}><Icon name="search" size={13} />Jump to<kbd>⌘K</kbd></button>
    <button class="btn primary small" onclick={() => (ui.create = { state: 'todo' })}><Icon name="plus" size={13} />New<kbd>C</kbd></button>
  </PageHeader>
  <div class="home">
    {#if live.home}
      <Strips home={live.home} alertsOnly />
      <section class="block needs" aria-labelledby="needs-h">
        <header>
          <h2 id="needs-h">Needs you</h2>
          {#if now?.needs.count}<span class="count hot">{now.needs.count}</span>{/if}
          <a class="open" href="/now" onclick={link}>Open</a>
        </header>
        {#if now === null}
          <div class="skeleton" style:height="120px"></div>
        {:else if !now.needs.count}
          <p class="quiet">Nothing waits on you.</p>
          {#if live.home.needs_me.system?.length}<p class="quiet">System: {live.home.needs_me.system.length} loom notices today, nothing for you to do.</p>{/if}
          {#if now.needs.waiting_on_review}
            <p class="quiet" data-waiting-review>{now.needs.waiting_on_review} approval{now.needs.waiting_on_review === 1 ? '' : 's'} waiting on review</p>
          {/if}
        {:else}
          <div class="needs-cards">
            {#each now.cards.slice(0, NEEDS_SHOWN) as card (card.id)}<NowCard {card} onanswered={load} />{/each}
          </div>
          {#if now.needs.waiting_on_review}
            <p class="quiet" data-waiting-review>{now.needs.waiting_on_review} approval{now.needs.waiting_on_review === 1 ? '' : 's'} waiting on review</p>
          {/if}
          {#if rest > 0}
            <a href="/now" onclick={link} data-needs-rest>{shown ? `${rest} more waiting on you` : `${rest} waiting on you: reviews, messages or answers that disagree`}</a>
          {/if}
        {/if}
      </section>
      <Reach reach={live.home.reach} />
      {#if live.home.live.attention.length}
        <section class="block attention" aria-labelledby="stopped-h">
          <header><h2 id="stopped-h">Stopped agents</h2><span class="count">{live.home.live.attention.length}</span></header>
          <ul class="stopped">
            {#each live.home.live.attention as r (r.id)}<AgentLine {r} />{/each}
          </ul>
        </section>
      {/if}
      <AtRisk limit={5} />
      <SessionCards />
      <Today />
      <footer class="machine" data-machine>
        <span>{machine}</span><span>·</span><span>{synced}</span><span>·</span><a href="/feed" onclick={link}>Everything that happened</a>
      </footer>
    {:else if live.homeError}
      <p class="stale" role="alert">Home couldn't load: {live.homeError}</p>
    {:else}
      {#each [140, 220, 120] as h, i (i)}<div class="skeleton" style:height="{h}px"></div>{/each}
    {/if}
  </div>
</main>

<style>
  .home {
    display: grid;
    gap: var(--s6);
    max-width: 1280px;
    padding: var(--s4) var(--s6) var(--s8);
    min-width: 0;
  }
  .home > :global(.block) {
    display: grid;
    gap: var(--s2);
    min-width: 0;
  }
  .home :global(.block > header) {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    flex-wrap: wrap;
    padding-bottom: var(--s2);
    border-bottom: 1px solid var(--line);
  }
  .home :global(.block h2) {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .home :global(.block > header .muted) {
    font-size: var(--text-sm);
    color: var(--text-3);
  }
  .open {
    margin-left: auto;
    font-size: var(--text-sm);
  }
  .needs-cards {
    display: grid;
    gap: var(--s3);
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 360px), 1fr));
  }
  .count {
    font-weight: 600;
  }
  .hot {
    color: var(--warning-ink);
  }
  .quiet {
    margin: 0;
    color: var(--text-3);
  }
  .stopped {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  .attention h2 {
    color: var(--critical-ink);
  }
  .machine {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    font-size: var(--text-sm);
    color: var(--text-3);
    padding-top: var(--s2);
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
      padding: var(--s3) var(--s4) var(--s6);
    }
  }
</style>
