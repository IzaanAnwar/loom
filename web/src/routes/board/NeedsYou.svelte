<script lang="ts">
  import type { Decision } from '../../lib/types';
  import DecisionItem from './DecisionItem.svelte';

  let { decisions, waiting = 0 }: { decisions: Decision[]; waiting?: number } = $props();

  const oldestFirst = $derived([...decisions].sort((a, b) => a.opened_at.localeCompare(b.opened_at)));
</script>

<section class="rail-block" aria-labelledby="needs-you-h">
  <h2 id="needs-you-h">Needs you <span class="count">{decisions.length}</span></h2>
  {#if oldestFirst.length}
    <div class="list">
      {#each oldestFirst as d (d.id)}
        <DecisionItem {d} />
      {/each}
    </div>
  {:else}
    <p class="muted empty">Nothing waits on you. Agents ask here with <code>loom decide ask</code>.</p>
  {/if}
  {#if waiting}<p class="muted empty" data-waiting-review>{waiting} approval{waiting === 1 ? '' : 's'} waiting on review</p>{/if}
</section>

<style>
  h2 {
    margin: 0 0 8px;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .count {
    color: var(--muted);
    font-weight: 600;
    margin-left: 4px;
  }
  .list {
    display: grid;
    gap: 6px;
  }
  .empty {
    margin: 0;
    font-size: var(--text-sm);
  }
</style>
