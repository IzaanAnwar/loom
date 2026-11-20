<script lang="ts">
  import type { SessionCard } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { link, workPath } from '../../lib/router.svelte';

  let { limit = 6 }: { limit?: number } = $props();
  let cards = $state<SessionCard[] | null>(null);

  $effect(() => {
    void live.home?.seq;
    api.cards().then((c) => (cards = c), () => (cards = cards ?? []));
  });

  const WORD: Record<SessionCard['status'], string> = {
    working: 'Working',
    waiting: 'Waiting on you',
    idle: 'Idle',
    resting: 'Resting',
    quiet: 'Stopped (no reply)',
  };
  const shown = $derived((cards ?? []).slice(0, limit));
</script>

<section class="block sessions" aria-labelledby="sessions-h">
  <header>
    <h2 id="sessions-h">Sessions</h2>
    {#if cards && cards.length > limit}<a class="open" href="/team" onclick={link}>All {cards.length}</a>{/if}
  </header>
  {#if cards === null}
    <div class="skeleton" aria-busy="true"></div>
  {:else if !cards.length}
    <p class="muted empty">No session is running.</p>
  {:else}
    <ul>
      {#each shown as c (c.session_id)}
        <li class="row" data-status={c.status}>
          <span class="dot" aria-hidden="true"></span>
          <a class="name" href="/sessions/{c.session_id}" onclick={link}>{c.handle}</a>
          <span class="state">{WORD[c.status]}</span>
          <span class="what">
            {#if c.item}<a href={workPath(c.item.id)} onclick={link}>{c.item.title}</a>&nbsp;·&nbsp;{/if}{c.doing}{#if c.waiting_on}<span class="wait">&nbsp;· waits on {c.waiting_on}</span>{/if}
          </span>
          {#if c.eta}<span class="eta">{c.eta}</span>{/if}
        </li>
        {#each c.subs ?? [] as sub (sub.handle)}
          <li class="row sub" data-status={sub.status === 'working' ? 'working' : 'idle'}>
            <span class="dot" aria-hidden="true"></span>
            <span class="name">{sub.handle.split('/').pop()}</span>
            <span class="state">{sub.kind}</span>
            <span class="what">
              {#if sub.item}<a href={workPath(sub.item.id)} onclick={link}>{sub.item.id} {sub.item.title}</a>&nbsp;·&nbsp;{/if}{sub.doing}{#if sub.waiting_on}<span class="wait">&nbsp;· waits on {sub.waiting_on}</span>{/if}
            </span>
          </li>
        {/each}
      {/each}
    </ul>
  {/if}
</section>

<style>
  header {
    display: flex;
    align-items: baseline;
    gap: 8px;
  }
  .open {
    margin-left: auto;
    font-size: var(--text-sm);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  .row {
    display: grid;
    grid-template-columns: 10px minmax(0, max-content) max-content minmax(0, 1fr) max-content;
    align-items: baseline;
    gap: 8px;
    padding: 6px 0;
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-muted);
    align-self: center;
  }
  [data-status='working'] .dot {
    background: var(--success-ink, var(--accent));
  }
  [data-status='waiting'] .dot {
    background: var(--warning-ink);
  }
  [data-status='quiet'] .dot,
  [data-status='resting'] .dot {
    background: var(--line);
  }
  .name {
    font-weight: 600;
    color: var(--text);
  }
  .sub {
    padding-left: 18px;
    border-bottom-style: dashed;
  }
  .sub .name {
    font-weight: 500;
  }
  .state,
  .eta,
  .wait {
    color: var(--text-muted);
  }
  .what {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .skeleton {
    height: 96px;
    border-radius: var(--radius);
    background: var(--control-bg);
  }
  .empty {
    margin: 0;
  }
  @media (max-width: 600px) {
    .row {
      grid-template-columns: 10px minmax(0, 1fr) max-content;
    }
    .what {
      grid-column: 2 / -1;
      white-space: normal;
    }
    .eta {
      display: none;
    }
  }
</style>
