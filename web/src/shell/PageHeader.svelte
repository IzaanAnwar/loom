<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon, { type IconName } from '../lib/icons/Icon.svelte';

  /** The bar on top of every page: icon and title on the left, the page's own controls on the right. */
  let { title, icon, sub, children }: { title: string; icon?: IconName; sub?: string; children?: Snippet } = $props();
</script>

<header class="bar">
  <h1>
    {#if icon}<Icon name={icon} size={15} />{/if}
    <span>{title}</span>
    {#if sub}<span class="sub">{sub}</span>{/if}
  </h1>
  {#if children}<div class="actions">{@render children()}</div>{/if}
</header>

<style>
  .bar {
    position: sticky;
    top: var(--banner-h, 0px);
    z-index: 3;
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-height: 44px;
    padding: 0 var(--s4);
    border-bottom: 1px solid var(--line);
    background: var(--surface-app);
  }
  h1 {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: 0;
    min-width: 0;
    font-size: var(--text-md);
    font-weight: 600;
    white-space: nowrap;
  }
  h1 :global(.icon) {
    color: var(--text-2);
  }
  .sub {
    color: var(--text-3);
    font-weight: 450;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin-left: auto;
    min-width: 0;
  }
  /* On a phone the page's controls wrap under the title instead of pushing the page sideways. */
  @media (max-width: 600px) {
    .bar {
      flex-wrap: wrap;
      row-gap: var(--s1);
      padding: var(--s1) var(--s4);
    }
    h1 {
      min-width: 0;
      max-width: 100%;
    }
    .actions {
      flex-wrap: wrap;
      max-width: 100%;
    }
  }
</style>
