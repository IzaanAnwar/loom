<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { link } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import type { Today } from '../../lib/types';

  /** The manager's five questions, one sentence each, counted by the same metrics as Overview and Progress. */
  let today = $state<Today | null>(null);
  let error = $state<string | null>(null);
  async function load() {
    try {
      today = await api.today();
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  onMount(() => void load());
  const later = throttle(() => void load(), 5000);
  $effect(() => {
    const e = live.lastEvent;
    if (e && /^(work|pr|release|decision|evidence)/.test(e.type)) later();
  });
  const LABEL: Record<string, string> = {
    needs_me: 'Needs you',
    shipped: 'Shipped',
    blocked: 'Blocked',
    waits: 'Waits',
    trend: 'Pace',
    plans: 'Plans',
    load: 'Load',
    output: 'Output',
  };
</script>

<section class="block today" aria-labelledby="today-h" data-today>
  <header><h2 id="today-h">Today</h2><span class="muted">this week, Monday to now (UTC)</span></header>
  {#if today}
    <dl>
      {#each today.answers as a (a.question)}
        <div class="row" data-question={a.question}>
          <dt><a href={a.href} onclick={link}>{LABEL[a.question] ?? a.question}</a></dt>
          <dd>{a.text}</dd>
        </div>
      {/each}
    </dl>
  {:else if error}
    <p class="stale" role="alert">Today couldn't load: {error}</p>
  {/if}
</section>

<style>
  dl {
    display: grid;
    gap: var(--s2);
    margin: 0;
  }
  .row {
    display: grid;
    grid-template-columns: 7rem minmax(0, 1fr);
    gap: var(--s3);
    align-items: baseline;
  }
  dt a {
    color: var(--text-2);
    font-size: 12px;
    text-decoration: none;
  }
  dt a:hover {
    color: var(--text);
  }
  dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  @media (max-width: 600px) {
    .row {
      grid-template-columns: minmax(0, 1fr);
      gap: 2px;
    }
  }
</style>
