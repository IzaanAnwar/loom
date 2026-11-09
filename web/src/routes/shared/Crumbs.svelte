<script lang="ts">
  import { link } from '../../lib/router.svelte';

  let { trail }: { trail: { label: string; href?: string }[] } = $props();
</script>

<nav class="crumbs" aria-label="Breadcrumbs">
  <ol>
    {#each trail as c, i (i)}
      <li>
        {#if c.href && i < trail.length - 1}
          <a href={c.href} onclick={link}>{c.label}</a>
        {:else}
          <span aria-current={i === trail.length - 1 ? 'page' : undefined}>{c.label}</span>
        {/if}
      </li>
    {/each}
  </ol>
  <span class="muted hint"><kbd>Esc</kbd> back</span>
</nav>

<style>
  .crumbs {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 12px;
    font-size: var(--text-sm);
  }
  ol {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
    min-width: 0;
  }
  li {
    display: inline-flex;
    gap: 4px;
    min-width: 0;
  }
  li + li::before {
    content: '/';
    color: var(--muted);
  }
  a {
    color: var(--muted);
  }
  a:hover {
    color: var(--fg);
  }
  span[aria-current] {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hint {
    margin-left: auto;
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  @media (max-width: 640px) {
    .hint {
      display: none;
    }
  }
</style>
