<script lang="ts">
  import type { Now } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText } from '../../lib/format';
  import { decisionPath, link } from '../../lib/router.svelte';
  import PageHeader from '../../shell/PageHeader.svelte';
  import PrLine from '../home/PrLine.svelte';
  import NowCard from './NowCard.svelte';
  import Reach from '../shared/Reach.svelte';

  let now = $state<Now | null>(null);
  let failed = $state(false);

  async function load() {
    try {
      now = await api.now();
      failed = false;
    } catch {
      failed = true;
    }
  }
  async function away(on: boolean) {
    now = await api.presence(on ? '12h' : null);
  }

  $effect(() => {
    void live.home?.seq;
    void load();
  });
</script>

<main data-page="now">
  <PageHeader title="Needs you" icon="inbox">
    {#if now}
      <button class="btn small" class:on={now.away} aria-pressed={now.away} onclick={() => away(!now!.away)}>
        {now.away ? 'Away: questions come here first' : "I'm away"}
      </button>
    {/if}
  </PageHeader>
  <div class="page">
    {#if !now && !failed}
      <div class="skeleton" aria-busy="true"></div>
      <div class="skeleton"></div>
    {:else if failed && !now}
      <p class="muted">Couldn't load what waits on you. <button class="btn small" onclick={load}>Retry</button></p>
    {:else if now}
      {#if now.sync_stalled}
        <p class="stale" role="status" data-sync="stalled">{now.sync_stalled}</p>
      {/if}
      <p class="lead">
        {#if now.needs.count === 0}
          Nothing waits on you. Questions from any session land here first.
        {:else}
          {now.needs.count} thing{now.needs.count === 1 ? '' : 's'} wait{now.needs.count === 1 ? 's' : ''} on you, oldest first.
        {/if}
      </p>
      <Reach reach={now.reach} />
      <div class="cards">
        {#each now.cards as card (card.id)}
          <NowCard {card} onanswered={load} />
        {/each}
      </div>
      {#if now.needs.messages?.length}
        <h2>Messages to you</h2>
        <ul class="list">
          {#each now.needs.messages as m (m.id)}
            <li>
              <span class="who">{m.from_name ?? m.from_actor} · {agoText(m.at, clock.now)}</span>
              <a href="/room/owner?thread={encodeURIComponent(m.id)}" onclick={link}>{m.text}</a>
            </li>
          {/each}
        </ul>
      {/if}
      {#if now.needs.conflicts?.length}
        <h2>Answers that disagree</h2>
        <ul class="list" data-conflicts>
          {#each now.needs.conflicts as c (`${c.decision}-${c.at}`)}
            <li>
              <span class="who">{c.decision}{c.other ? ` and ${c.other}` : ''} · {agoText(c.at, clock.now)}</span>
              <a href={decisionPath(c.decision)} onclick={link}>{c.what}</a>
              <span class="pair">Answered “{c.standing}” and “{c.other_answer}”: open it to say which stands.</span>
            </li>
          {/each}
        </ul>
      {/if}
      {#if now.needs.reviews.length}
        <h2>Your reviews</h2>
        <ul class="list">
          {#each now.needs.reviews as pr (pr.url)}<PrLine {pr} author />{/each}
        </ul>
      {/if}
      {#if now.needs.waiting_on_review}
        <p class="muted quiet">{now.needs.waiting_on_review} approval{now.needs.waiting_on_review === 1 ? '' : 's'} still being reviewed by agents; they come here when ready.</p>
      {/if}
    {/if}
  </div>
</main>

<style>
  .stale {
    margin: 0;
    padding: 8px 12px;
    border: 1px solid var(--warning-ink);
    border-radius: var(--radius);
    color: var(--text);
    font-size: var(--text-sm);
  }
  .page {
    max-width: 720px;
    padding: 16px 16px 48px;
    display: grid;
    gap: 14px;
  }
  .lead {
    margin: 0;
    font-size: var(--text-md);
  }
  .cards {
    display: grid;
    gap: 12px;
  }
  h2 {
    margin: 8px 0 0;
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 8px;
  }
  .list li {
    display: grid;
    gap: 2px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .pair {
    font-size: var(--text-sm);
  }
  .who,
  .quiet {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .on {
    border-color: var(--accent);
  }
  .skeleton {
    height: 140px;
    border-radius: var(--radius);
    background: var(--control-bg);
  }
</style>
