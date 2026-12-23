<script lang="ts" generics="T">
  import type { Snippet } from 'svelte';
  import type { Column } from './column';

  /** LOOM-574: the board's table: sortable columns (click a header; again to reverse), a filter over every column's
   *  text, a sticky header, density from the tokens, a "changed since you looked" marker per row, and a row action
   *  (click or Enter). */
  let {
    rows,
    columns,
    rowKey,
    sort: initialSort,
    filter = true,
    placeholder = 'Filter',
    empty = 'Nothing here.',
    maxHeight,
    onrow,
    selected = null,
    changed,
    toolbar,
    label,
    noun = 'rows',
  }: {
    rows: T[];
    columns: Column<T>[];
    rowKey: (r: T) => string;
    sort?: { key: string; desc?: boolean };
    filter?: boolean;
    placeholder?: string;
    empty?: string;
    maxHeight?: string;
    onrow?: (r: T) => void;
    selected?: string | null;
    changed?: (r: T) => boolean;
    toolbar?: Snippet;
    label: string;
    noun?: string;
  } = $props();

  // svelte-ignore state_referenced_locally
  let sortKey = $state(initialSort?.key ?? null);
  // svelte-ignore state_referenced_locally
  let desc = $state(initialSort?.desc ?? false);
  let query = $state('');

  function text(c: Column<T>, r: T): string {
    const v = c.text ? c.text(r) : c.value(r);
    return v == null ? '' : String(v);
  }
  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    let out = q ? rows.filter((r) => columns.some((c) => text(c, r).toLowerCase().includes(q))) : [...rows];
    const col = columns.find((c) => c.key === sortKey);
    if (col) {
      out = out.sort((a, b) => {
        const x = col.value(a);
        const y = col.value(b);
        if (x == null && y == null) return 0;
        if (x == null) return 1;
        if (y == null) return -1;
        const d = typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y), undefined, { numeric: true });
        return desc ? -d : d;
      });
    }
    return out;
  });
  function sortBy(c: Column<T>) {
    if (c.sortable === false) return;
    if (sortKey === c.key) desc = !desc;
    else {
      sortKey = c.key;
      desc = c.align === 'right';
    }
  }
  function aria(c: Column<T>): 'ascending' | 'descending' | 'none' {
    return sortKey === c.key ? (desc ? 'descending' : 'ascending') : 'none';
  }
</script>

<div class="dt">
  {#if filter || toolbar}
    <div class="bar">
      {#if filter}
        <input class="q" type="search" bind:value={query} {placeholder} aria-label="Filter {label}" />
      {/if}
      {@render toolbar?.()}
      <span class="count">{shown.length === rows.length ? rows.length : `${shown.length} of ${rows.length}`} {noun}</span>
    </div>
  {/if}
  <div class="scroll" style:max-height={maxHeight}>
    <table aria-label={label}>
      <thead>
        <tr>
          {#each columns as c (c.key)}
            <th scope="col" class="{c.align ?? 'left'}{c.fit ? ' fit' : ''}" style:width={c.width} aria-sort={aria(c)}>
              {#if c.sortable === false}
                {c.label}
              {:else}
                <button onclick={() => sortBy(c)}>
                  {c.label}<span class="arrow" aria-hidden="true">{sortKey === c.key ? (desc ? '↓' : '↑') : ''}</span>
                </button>
              {/if}
            </th>
          {/each}
        </tr>
      </thead>
      <tbody>
        {#each shown as r (rowKey(r))}
          <tr
            class:link={!!onrow}
            class:sel={selected === rowKey(r)}
            data-row={rowKey(r)}
            tabindex={onrow ? 0 : undefined}
            onclick={() => onrow?.(r)}
            onkeydown={(e) => e.key === 'Enter' && onrow?.(r)}
          >
            {#each columns as c, i (c.key)}
              <td class="{c.align ?? 'left'}{c.fit ? ' fit' : ''}">
                {#if i === 0 && changed?.(r)}<span class="new" title="Changed since you last looked"><span class="sr">changed</span></span>{/if}
                {#if c.cell}{@render c.cell(r)}{:else}{text(c, r)}{/if}
              </td>
            {/each}
          </tr>
        {:else}
          <tr><td class="empty" colspan={columns.length}>{query ? `Nothing matches “${query}”.` : empty}</td></tr>
        {/each}
      </tbody>
    </table>
  </div>
</div>

<style>
  .dt {
    display: grid;
    gap: var(--s2);
    min-width: 0;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
  }
  .q {
    width: 220px;
    max-width: 100%;
    height: var(--control);
    padding: 0 var(--s2);
    border: 1px solid var(--control-border);
    border-radius: var(--radius-sm);
    background: var(--control-bg);
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
  }
  .q:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -1px;
  }
  .count {
    margin-left: auto;
    color: var(--text-2);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .scroll {
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th {
    position: sticky;
    top: 0;
    z-index: 1;
    background: var(--surface);
    border-bottom: 1px solid var(--line-strong);
    padding: 0;
    font-weight: 500;
    color: var(--text-2);
    white-space: nowrap;
  }
  th:not(:has(button)) {
    padding: var(--cell-y) var(--cell-x);
  }
  th button {
    all: unset;
    padding: var(--cell-y) var(--cell-x);
    display: inline-flex;
    gap: 4px;
    width: 100%;
    box-sizing: border-box;
    cursor: pointer;
    justify-content: inherit;
  }
  th.right button {
    justify-content: flex-end;
    flex-direction: row-reverse;
  }
  .fit {
    width: 1%;
    white-space: nowrap;
  }
  td:first-child {
    position: relative;
    padding-left: calc(var(--cell-x) + 8px);
  }
  th:first-child button,
  th:first-child:not(:has(button)) {
    padding-left: calc(var(--cell-x) + 8px);
  }
  th button:hover {
    color: var(--text);
  }
  th button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .arrow {
    width: 0.7em;
  }
  td {
    padding: var(--cell-y) var(--cell-x);
    border-bottom: 1px solid var(--line);
    color: var(--text);
    vertical-align: top;
  }
  tr:last-child td {
    border-bottom: 0;
  }
  .right {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  tr.link {
    cursor: pointer;
  }
  tr.link:hover td {
    background: var(--surface-hover);
  }
  tr.sel td {
    background: var(--accent-soft);
  }
  tr:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .empty {
    color: var(--text-2);
    text-align: center;
    padding: var(--s4);
  }
  .new {
    position: absolute;
    left: 5px;
    top: calc(var(--cell-y) + 0.6em);
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
</style>
