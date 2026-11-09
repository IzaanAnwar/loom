<script lang="ts">
  import { clock } from '../../lib/clock.svelte';
  import { GH_STALE_MS, clockTime, syncedText } from '../../lib/format';

  let { at }: { at: string | null } = $props();

  const stale = $derived(!at || clock.now - Date.parse(at) > GH_STALE_MS);
</script>

<span class="synced" data-synced={at ?? 'never'} title={at ? `GitHub data from ${clockTime(at)} (${at})` : 'loom sync gh has not run'}>
  GitHub {at ? syncedText(at, clock.now) : 'never synced'}
  {#if stale}<span class="chip warning">stale</span>{/if}
</span>

<style>
  .synced {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: var(--text-xs);
    font-weight: 500;
    color: var(--muted);
    white-space: nowrap;
  }
  .chip {
    height: 16px;
    padding: 0 6px;
    font-size: 10px;
  }
</style>
