<script lang="ts">
  import { api } from '../../lib/api';
  import { openRow } from '../../lib/search';
  import type { SearchRow as Row } from '../../lib/types';
  import SearchRow from '../search/SearchRow.svelte';

  /** Up to 5 rows near this item in meaning (items, moments, PRs, messages, docs); hidden when nothing is close. */
  let { id }: { id: string } = $props();

  let rows = $state<Row[]>([]);

  $effect(() => {
    const at = id;
    let current = true;
    api.searchRelated(at).then(
      (r) => current && (rows = r),
      () => current && (rows = []),
    );
    return () => {
      current = false;
    };
  });
</script>

{#if rows.length}
  <section class="sec" aria-label="Related" data-related>
    <h3>Related</h3>
    <ul>
      {#each rows as r (r.id)}
        <li>
          <button class="row" onclick={() => openRow(r)} title={r.title}><SearchRow row={r} /></button>
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  .sec {
    display: grid;
    min-width: 0;
    gap: var(--s2);
    padding-top: var(--s3);
    border-top: 1px solid var(--line);
  }
  h3 {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
  }
  ul {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    margin: 0 calc(-1 * var(--s2));
    padding: 0;
    list-style: none;
  }
  .row {
    all: unset;
    box-sizing: border-box;
    display: flex;
    align-items: flex-start;
    gap: var(--s2);
    width: 100%;
    min-width: 0;
    min-height: 52px;
    padding: 7px var(--s2);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .row:hover,
  .row:focus-visible {
    background: var(--surface-hover);
  }
  @media (max-width: 720px) {
    .row {
      min-height: 56px;
    }
  }
</style>
