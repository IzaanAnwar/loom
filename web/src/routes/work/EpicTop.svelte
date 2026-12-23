<script lang="ts">
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import type { EpicRow } from '../../lib/types';
  import ProgressRow from '../shared/ProgressRow.svelte';

  /** LOOM-503: this epic's progress row at the top of its page, the same row the Roadmap and Home show. */
  let { id }: { id: string } = $props();
  let row = $state<EpicRow | null>(null);
  let error = $state<string | null>(null);
  $effect(() => {
    const want = id;
    void live.home?.seq;
    api.epicRow(want).then(
      (r) => {
        if (want !== id) return;
        row = r;
        error = null;
      },
      (e) => want === id && (error = (e as Error).message),
    );
  });
</script>

{#if row}
  <div class="top" aria-label="Progress"><ProgressRow {row} linked={false} titled={false} /></div>
{:else if error}
  <p class="err" role="status">Progress unavailable: {error}</p>
{/if}

<style>
  .top {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    margin: var(--s2) 0;
  }
  .err {
    margin: var(--s2) 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
</style>
