<script lang="ts">
  import type { Snippet } from 'svelte';

  /** A board card's frame, shared by the laptop board and the team hub: id row, a two-line title that opens the
   *  card, then the caller's facts. `lead` sits before the id, `trail` at the row's end. */
  let {
    id,
    title,
    peeked = false,
    onopen,
    onfocus,
    onkeydown,
    lead,
    trail,
    children,
    ...attrs
  }: {
    id: string;
    title: string;
    peeked?: boolean;
    onopen: () => void;
    onfocus?: () => void;
    onkeydown?: (e: KeyboardEvent) => void;
    lead?: Snippet;
    trail?: Snippet;
    children?: Snippet;
    [attr: `data-${string}`]: string | undefined;
  } = $props();
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<article class="card" class:peeked {...attrs} tabindex="0" aria-label="{id} {title}" {onfocus} {onkeydown}>
  <div class="top">
    {@render lead?.()}
    <span class="id">{id}</span>
    <span class="grow"></span>
    {@render trail?.()}
  </div>
  <button class="title" onclick={onopen} tabindex="-1">{title}</button>
  {@render children?.()}
</article>

<style>
  .card {
    position: relative;
    display: grid;
    gap: 6px;
    padding: 8px 10px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    cursor: default;
    transition:
      border-color var(--fast) var(--ease),
      background var(--fast) var(--ease),
      box-shadow var(--medium) var(--ease);
  }
  .card:hover {
    border-color: var(--line-strong);
  }
  .card:focus-visible {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .card.peeked {
    border-color: var(--accent);
  }
  .top {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .id {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .grow {
    flex: 1;
  }
  .title {
    all: unset;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    color: var(--text);
    font-weight: 500;
    line-height: 1.35;
    cursor: pointer;
    overflow-wrap: anywhere;
  }
  .title::after {
    content: '';
    position: absolute;
    inset: 0;
  }
</style>
