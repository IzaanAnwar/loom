<script lang="ts" generics="T">
  import type { Snippet } from 'svelte';
  import Icon from '../../lib/icons/Icon.svelte';

  /** Dense rows in folding groups, each with a heading and a count; shared by the laptop list and the team hub's.
   *  The caller draws a group's icon and each row's content; `rowAttrs` gives the row its data attributes. */
  let {
    groups,
    id,
    title,
    active,
    onfocus,
    onopen,
    rowAttrs,
    icon,
    row,
    empty,
  }: {
    groups: { key: string; label: string; items: T[] }[];
    id: (item: T) => string;
    title: (item: T) => string;
    active: (item: T) => boolean;
    onfocus?: (item: T) => void;
    onopen?: (item: T) => void;
    rowAttrs?: (item: T) => Record<string, string>;
    icon?: Snippet<[string]>;
    row: Snippet<[T]>;
    empty: Snippet;
  } = $props();

  let closed = $state<Record<string, boolean>>({});
</script>

<div class="list" role="list">
  {#each groups as g (g.key)}
    <section class="group" aria-label="{g.label}, {g.items.length}">
      <button class="gh" onclick={() => (closed[g.key] = !closed[g.key])} aria-expanded={!closed[g.key]}>
        <span class="chev" class:shut={closed[g.key]}><Icon name="down" size={12} /></span>
        {@render icon?.(g.key)}
        <span class="gl">{g.label}</span>
        <span class="count">{g.items.length}</span>
      </button>
      {#if !closed[g.key]}
        {#each g.items as item (id(item))}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div class="row" class:peeked={active(item)} role="listitem" data-card={id(item)} {...rowAttrs?.(item)} tabindex="0" aria-label="{id(item)} {title(item)}" onfocus={() => onfocus?.(item)}
            onkeydown={(e) => {
              if (onopen && (e.key === 'Enter' || e.key === ' ') && e.target === e.currentTarget) {
                e.preventDefault();
                onopen(item);
              }
            }}
          >
            {@render row(item)}
          </div>
        {/each}
      {/if}
    </section>
  {:else}
    <p class="empty">{@render empty()}</p>
  {/each}
</div>

<style>
  .list {
    padding-bottom: var(--s8);
  }
  .gh {
    all: unset;
    position: sticky;
    top: 0;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: var(--s2);
    width: 100%;
    box-sizing: border-box;
    height: 34px;
    padding: 0 var(--s4);
    background: var(--surface-sunken);
    border-bottom: 1px solid var(--line);
    font-weight: 500;
    cursor: pointer;
  }
  .gh:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .chev {
    display: inline-flex;
    color: var(--text-3);
    transition: transform var(--fast) var(--ease);
  }
  .chev.shut {
    transform: rotate(-90deg);
  }
  .row {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: var(--row);
    padding: 0 var(--s4);
    border-bottom: 1px solid var(--line);
    transition: background var(--fast) var(--ease);
  }
  .row:hover {
    background: var(--surface-hover);
  }
  .row:focus-visible,
  .row.peeked {
    outline: none;
    background: var(--surface-active);
  }
  .row:focus-visible::before {
    content: '';
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    width: 2px;
    background: var(--accent);
  }
  .empty {
    padding: var(--s8) var(--s4);
    color: var(--text-2);
    text-align: center;
  }</style>
