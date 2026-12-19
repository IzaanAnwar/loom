<script lang="ts">
  import type { Snippet } from 'svelte';

  /** LOOM-574: what every chart sits in: its title, a legend for two or more series, and a table view of the same
   *  numbers (the accessible reading, and the one for colours that are hard to tell apart). */
  let {
    title,
    note,
    legend = [],
    table,
    children,
    actions,
  }: {
    title: string;
    note?: string;
    legend?: { label: string; color: string; dashed?: boolean; hollow?: boolean }[];
    table: { head: string[]; rows: (string | number)[][] };
    children: Snippet;
    actions?: Snippet;
  } = $props();
  let asTable = $state(false);
</script>

<figure class="chart" data-chart={title}>
  <figcaption>
    <span class="head"><span class="title">{title}</span>{#if note}<span class="note">{note}</span>{/if}</span>
    {#if legend.length > 1}
      <ul class="legend" aria-label="Legend">
        {#each legend as l (l.label)}
          <li><span class="key" class:dashed={l.dashed} class:hollow={l.hollow} style:--c={l.color}></span>{l.label}</li>
        {/each}
      </ul>
    {/if}
    {@render actions?.()}
    <button class="toggle" aria-pressed={asTable} onclick={() => (asTable = !asTable)}>{asTable ? 'Chart' : 'Table'}</button>
  </figcaption>
  {#if asTable}
    <div class="table-wrap">
      <table>
        <thead><tr>{#each table.head as h, i (i)}<th scope="col" class:num={i > 0}>{h}</th>{/each}</tr></thead>
        <tbody>
          {#each table.rows as row, r (r)}
            <tr>{#each row as cell, i (i)}<td class:num={i > 0}>{cell}</td>{/each}</tr>
          {:else}
            <tr><td colspan={table.head.length} class="empty">No data in this range.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else}
    {@render children()}
  {/if}
</figure>

<style>
  .chart {
    margin: 0;
    min-width: 0;
    display: grid;
    gap: var(--s2);
  }
  figcaption {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
    font-size: var(--text-sm);
  }
  .title {
    font-weight: 600;
    color: var(--text);
  }
  .note {
    color: var(--text-2);
  }
  .head {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 2px var(--s3);
  }
  .legend {
    order: 2;
    flex-basis: 100%;
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    margin: 0;
    padding: 0;
    list-style: none;
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .legend li {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .key {
    width: 10px;
    height: 10px;
    border-radius: 2px;
    background: var(--c);
  }
  .key.dashed {
    width: 16px;
    height: 2px;
    border-radius: 0;
    background: repeating-linear-gradient(90deg, var(--c) 0 4px, transparent 4px 7px);
  }
  .key.hollow {
    border-radius: 50%;
    background: var(--surface);
    box-shadow: inset 0 0 0 1.5px var(--c);
  }
  .toggle {
    border: 1px solid var(--line);
    background: var(--surface);
    color: var(--text-2);
    border-radius: var(--radius-sm);
    font: inherit;
    font-size: var(--text-xs);
    padding: 2px 8px;
    cursor: pointer;
  }
  @media (max-width: 600px) {
    .toggle {
      min-height: 32px;
      padding: 2px 12px;
    }
  }
  .toggle:hover {
    color: var(--text);
    background: var(--surface-hover);
  }
  .toggle:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .table-wrap {
    max-height: 260px;
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th,
  td {
    padding: var(--cell-y) var(--cell-x);
    border-bottom: 1px solid var(--line);
    text-align: left;
  }
  th {
    position: sticky;
    top: 0;
    background: var(--surface);
    color: var(--text-2);
    font-weight: 500;
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .empty {
    color: var(--text-2);
  }
</style>
