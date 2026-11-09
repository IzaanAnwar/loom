<script lang="ts">
  /** Categories as horizontal bars, largest first, each labelled with its value. */
  let { rows, empty = 'Nothing yet', format = (n: number) => String(n) }: { rows: { key: string; value: number; note?: string }[]; empty?: string; format?: (n: number) => string } =
    $props();
  const max = $derived(Math.max(1, ...rows.map((r) => r.value)));
</script>

{#if rows.length}
  <ul class="rb">
    {#each rows as r (r.key)}
      <li title="{r.key}: {format(r.value)}{r.note ? ` · ${r.note}` : ''}">
        <span class="k">{r.key}</span>
        <span class="track"><span class="bar" style:width="{(100 * r.value) / max}%"></span></span>
        <span class="v">{format(r.value)}</span>
      </li>
    {/each}
  </ul>
{:else}
  <p class="empty">{empty}</p>
{/if}

<style>
  .rb {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 6px;
  }
  li {
    display: grid;
    grid-template-columns: minmax(80px, 38%) 1fr auto;
    align-items: center;
    gap: var(--s2);
    font-size: var(--text-sm);
  }
  .k {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
  }
  .track {
    height: 6px;
  }
  .bar {
    display: block;
    height: 100%;
    min-width: 2px;
    border-radius: 0 3px 3px 0;
    background: var(--accent);
    opacity: 0.75;
  }
  .v {
    font-variant-numeric: tabular-nums;
    color: var(--text);
  }
  .empty {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
</style>
