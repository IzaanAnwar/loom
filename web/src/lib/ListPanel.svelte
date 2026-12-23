<script lang="ts">
  import IdRef from './IdRef.svelte';

  /** LOOM-574: the list behind a number or a chart mark: what a column, a dot or a count is made of, each item a
   *  link with its preview. Esc or Close puts the page back. */
  type Row = { id: string; title: string; meta?: string };
  let { title, rows, onclose }: { title: string; rows: Row[]; onclose: () => void } = $props();
  let panel = $state<HTMLElement | null>(null);
  $effect(() => panel?.focus());
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />
<aside class="panel" aria-label={title} tabindex="-1" bind:this={panel} data-list-panel>
  <header>
    <h2>{title}</h2>
    <span class="n">{rows.length}</span>
    <button class="btn ghost small" onclick={onclose}>Close</button>
  </header>
  <ul>
    {#each rows as r (r.id)}
      <li>
        <IdRef id={r.id} title={r.title} />
        {#if r.meta}<span class="meta">{r.meta}</span>{/if}
      </li>
    {:else}
      <li class="empty">Nothing behind this one.</li>
    {/each}
  </ul>
</aside>

<style>
  .panel {
    position: fixed;
    top: 8px;
    right: 8px;
    bottom: 8px;
    z-index: 25;
    width: min(420px, calc(100vw - 16px));
    display: flex;
    flex-direction: column;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow-float);
    outline: none;
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: var(--s2) var(--s3);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .n {
    color: var(--text-2);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
    margin-right: auto;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: var(--s1) 0;
    overflow: auto;
  }
  li {
    display: grid;
    gap: 2px;
    padding: var(--cell-y) var(--s3);
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .meta {
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .empty {
    color: var(--text-2);
  }
</style>
