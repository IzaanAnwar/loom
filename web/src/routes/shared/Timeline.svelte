<script lang="ts">
  import type { Event } from '../../lib/types';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { NOISY, agoText, clockTime, describe } from '../../lib/format';
  import { chronological, eventHref } from '../../lib/events';
  import { link, route } from '../../lib/router.svelte';
  import EventIcon from './EventIcon.svelte';

  /** `reveal`: a seq that must be shown even when it is a routine event (the run page's jump to its first failure). */
  let { events, label = 'History', reveal = null }: { events: Event[]; label?: string; reveal?: number | null } = $props();

  let all = $state(false);

  const ordered = $derived(chronological(events).reverse());
  const shown = $derived(all ? ordered : ordered.filter((e) => !NOISY.has(e.type) || e.seq === reveal));
  const hidden = $derived(ordered.length - shown.length);
  const day = (ts: string) => new Date(ts).toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' });
</script>

<section class="timeline" aria-label={label}>
  <header>
    <h2>{label}</h2>
    <span class="muted count">{shown.length}</span>
    <span class="spacer"></span>
    {#if hidden || all}
      <label class="toggle">
        <input type="checkbox" bind:checked={all} />
        All events{hidden ? ` (+${hidden})` : ''}
      </label>
    {/if}
  </header>
  <ol>
    {#each shown as e, i (e.seq)}
      {@const href = eventHref(e)}
      {#if i === 0 || day(shown[i - 1].ts) !== day(e.ts)}
        <li class="day muted" aria-hidden="true">{day(e.ts)}</li>
      {/if}
      <li data-seq={e.seq} class:owner={e.source === 'ui'}>
        <EventIcon type={e.type} />
        <time class="mono muted" datetime={e.ts} title="{agoText(e.ts, clock.now)} · {e.ts}">{clockTime(e.ts)}</time>
        {#if href && href !== route.path}
          <a {href} onclick={link}>{describe(e, live.runKinds)}</a>
        {:else}
          <span>{describe(e, live.runKinds)}</span>
        {/if}
      </li>
    {:else}
      <li class="muted none">No events yet.</li>
    {/each}
  </ol>
</section>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 4px;
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .count {
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .spacer {
    flex: 1;
  }
  .toggle {
    display: inline-flex;
    gap: 4px;
    align-items: center;
    font-size: var(--text-xs);
    color: var(--muted);
  }
  ol {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 1px;
    font-size: var(--text-sm);
  }
  li {
    display: grid;
    grid-template-columns: 12px 64px minmax(0, 1fr);
    align-items: baseline;
    gap: 8px;
    padding: 2px 4px;
    border-radius: 6px;
    border-left: 2px solid transparent;
  }
  li.owner {
    border-left-color: var(--primary);
  }
  li.day {
    display: block;
    padding: 8px 4px 2px;
    font-size: var(--text-xs);
    font-weight: 600;
  }
  li.none {
    display: block;
  }
  time {
    font-size: var(--text-xs);
    font-weight: 500;
  }
  a,
  span {
    overflow-wrap: anywhere;
  }
  a {
    color: inherit;
  }
  a:hover {
    color: var(--primary);
    text-decoration: none;
  }
</style>
