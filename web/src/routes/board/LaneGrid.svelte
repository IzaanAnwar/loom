<script lang="ts" generics="T">
  import type { Snippet } from 'svelte';
  import Icon from '../../lib/icons/Icon.svelte';

  /** The board's columns and swimlanes, shared by the laptop board and the team hub. The caller draws each column
   *  head and each cell; a lane folds when its heading is clicked. With `grouped` off there is one unnamed lane. */
  let {
    columns,
    lanes,
    grouped,
    head,
    cell,
  }: {
    columns: { key: string }[];
    lanes: { key: string; label: string; cells: Record<string, T[]> }[];
    grouped: boolean;
    head: Snippet<[string]>;
    cell: Snippet<[string, T[]]>;
  } = $props();

  let shut = $state<Record<string, boolean>>({});
</script>

<div class="board" style:--cols={columns.length}>
  <div class="heads">
    {#each columns as col (col.key)}
      <div class="colhead">{@render head(col.key)}</div>
    {/each}
  </div>
  {#each lanes as lane (lane.key)}
    {#if grouped}
      {@const n = Object.values(lane.cells).reduce((s, l) => s + l.length, 0)}
      <button class="lane" onclick={() => (shut[lane.key] = !shut[lane.key])} aria-expanded={!shut[lane.key]}>
        <span class="chev" class:shut={shut[lane.key]}><Icon name="down" size={12} /></span>
        <span>{lane.label}</span><span class="count">{n}</span>
      </button>
    {/if}
    {#if !shut[lane.key]}
      <div class="cells">
        {#each columns as col (col.key)}
          <div class="cell" data-column={col.key}>{@render cell(col.key, lane.cells[col.key] ?? [])}</div>
        {/each}
      </div>
    {/if}
  {/each}
</div>

<style>
  .board {
    --colw: clamp(var(--colmin, 220px), calc((100cqw - 24px - (var(--cols) - 1) * 12px) / var(--cols)), 340px);
    flex: 1;
    overflow: auto;
    padding: 0 var(--s3) var(--s6);
  }
  .heads,
  .cells {
    display: grid;
    grid-template-columns: repeat(var(--cols), var(--colw));
    gap: var(--s3);
    width: max-content;
  }
  .heads {
    position: sticky;
    top: 0;
    z-index: 2;
    padding-top: var(--s3);
    background: var(--surface-app);
  }
  .colhead {
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 32px;
    padding: 0 4px 0 6px;
    font-weight: 500;
  }
  .colhead :global(.cl) {
    white-space: nowrap;
  }
  .lane {
    all: unset;
    position: sticky;
    left: 0;
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 32px;
    margin-top: var(--s3);
    padding: 0 6px;
    font-weight: 500;
    cursor: pointer;
  }
  .lane:focus-visible {
    outline: 2px solid var(--accent);
  }
  .chev {
    display: inline-flex;
    color: var(--text-3);
    transition: transform var(--fast) var(--ease);
  }
  .chev.shut {
    transform: rotate(-90deg);
  }
  .cell {
    position: relative;
    display: flex;
    flex-direction: column;
    min-height: 48px;
    padding: 4px;
    border-radius: var(--radius);
    background: var(--surface-sunken);
  }
  @media (max-width: 640px) {
    .board {
      --colw: 84vw;
      scroll-snap-type: x mandatory;
    }
    .cell {
      scroll-snap-align: start;
    }
  }</style>
