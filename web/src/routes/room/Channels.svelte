<script lang="ts">
  import type { Channel } from '../../lib/types';
  import { link } from '../../lib/router.svelte';
  import { channelPath } from './room';

  let { channels, current, onpick }: { channels: Channel[] | null; current: string; onpick?: () => void } = $props();

  const fixed = $derived((channels ?? []).filter((c) => c.kind === 'all' || c.kind === 'owner'));
  const repos = $derived((channels ?? []).filter((c) => c.kind === 'repo'));
  const items = $derived((channels ?? []).filter((c) => c.kind === 'item'));
</script>

{#snippet row(c: Channel)}
  <li>
    <a
      class="ch"
      class:on={c.id === current}
      class:unread={c.unread > 0}
      class:item={c.kind === 'item'}
      href={channelPath(c.id)}
      onclick={(e) => (link(e), onpick?.())}
      data-channel={c.id}
      aria-current={c.id === current ? 'page' : undefined}
      title={c.kind === 'item' ? `${c.id} ${c.label}` : c.label}
    >
      {#if c.kind === 'item'}<span class="id">{c.id}</span>{:else if c.kind === 'repo'}<span class="hash" aria-hidden="true">#</span>{/if}
      <span class="label">{c.label}</span>
      {#if c.open}<span class="open" title="{c.open} {c.open === 1 ? 'question' : 'questions'} waiting for a reply">{c.open} waiting</span>{/if}
      {#if c.unread}<span class="badge" aria-label="{c.unread} unread">{c.unread}</span>{/if}
    </a>
  </li>
{/snippet}

<nav class="channels" aria-label="Channels">
  {#if !channels}
    <ul class="list" aria-hidden="true">{#each [0, 1, 2, 3, 4] as i (i)}<li><span class="skel"></span></li>{/each}</ul>
  {:else}
    <ul class="list">{#each fixed as c (c.id)}{@render row(c)}{/each}</ul>
    {#if repos.length}
      <h3>Repos</h3>
      <ul class="list">{#each repos as c (c.id)}{@render row(c)}{/each}</ul>
    {/if}
    <h3>Items</h3>
    <ul class="list">
      {#each items as c (c.id)}{@render row(c)}{:else}<li class="none">Items get a channel when someone writes about them.</li>{/each}
    </ul>
  {/if}
</nav>

<style>
  .channels {
    display: grid;
    align-content: start;
    gap: var(--s1);
    padding: var(--s3) var(--s2);
    min-width: 0;
  }
  h3 {
    margin: var(--s3) var(--s2) var(--s1);
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  .list {
    display: grid;
    gap: 1px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .list li {
    min-width: 0;
  }
  .ch {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 30px;
    padding: 0 var(--s2);
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-sm);
    text-decoration: none;
    min-width: 0;
  }
  .ch:hover {
    background: var(--surface-hover);
  }
  .ch.on {
    background: var(--surface-active);
    color: var(--text);
  }
  .ch.unread .label {
    color: var(--text);
    font-weight: 600;
  }
  .id {
    flex: none;
    min-width: 7ch;
    color: var(--text-3);
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .hash {
    color: var(--text-3);
  }
  .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* Item titles wrap to two lines; the whole title is on hover. */
  .ch.item {
    align-items: baseline;
    padding-top: 5px;
    padding-bottom: 5px;
  }
  .ch.item .label {
    white-space: normal;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow-wrap: anywhere;
    line-height: 1.35;
  }
  .open {
    flex: none;
    color: var(--amber-ink);
    font-size: var(--text-xs);
  }
  .badge {
    flex: none;
    min-width: 18px;
    padding: 0 5px;
    border-radius: var(--radius-pill);
    background: var(--accent);
    color: var(--on-accent);
    font-size: var(--text-xs);
    font-weight: 600;
    line-height: 18px;
    text-align: center;
  }
  .none {
    padding: var(--s1) var(--s2);
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .skel {
    display: block;
    height: 22px;
    margin: 4px var(--s2);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
</style>
