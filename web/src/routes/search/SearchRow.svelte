<script lang="ts">
  import Icon from '../../lib/icons/Icon.svelte';
  import { KIND_ICON, ledTo, runs } from '../../lib/search';
  import type { SearchRow } from '../../lib/types';

  /** One result: what it is, where it matched (the matched words in weight 600), and where it stands. */
  let { row, top = false }: { row: SearchRow; top?: boolean } = $props();

  const led = $derived(ledTo(row));
  /** LOOM-655: the owner's messages show when, to the minute, so newest first can be seen. */
  const right = $derived(
    row.kind === 'prompt' && row.at
      ? `${row.session ?? ''} · ${new Date(row.at).toLocaleString([], { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })}`
      : (row.state ?? ''),
  );
</script>

<span class="icon" aria-hidden="true"><Icon name={KIND_ICON[row.kind]} size={16} /></span>
<span class="text">
  <span class="line1">
    <span class="title">{#if top}<span class="tag">Top hit</span>{/if}{row.title}</span>
    {#if led}<span class="chip" title="Led to {led}">→ {led}</span>{/if}
    {#if right}<span class="state">{right}</span>{/if}
  </span>
  {#if row.snippet}
    <span class="line2">
      {#if row.why === 'similar'}<span class="where" title="Found by meaning, not by your words">similar ·</span>{:else if row.where}<span class="where">{row.where} ·</span>{/if}
      {#each runs(row.snippet, row.marks) as r, i (i)}{#if r.hit}<b>{r.text}</b>{:else}{r.text}{/if}{/each}
      {#if row.more > 0}<span class="more">+{row.more}</span>{/if}
    </span>
  {/if}
  {#if row.reply}<span class="line2 reply" data-reply><span class="where">Agent replied ·</span>{row.reply}</span>{/if}
</span>

<style>
  .icon {
    flex: none;
    display: grid;
    place-items: center;
    width: 24px;
    height: 20px;
    color: var(--text-3);
  }
  .text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .line1 {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    min-width: 0;
    font-size: 14px;
    line-height: 20px;
    color: var(--text);
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tag {
    margin-right: var(--s2);
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-2);
  }
  .reply {
    color: var(--text-2);
    padding-left: 12px;
    border-left: 2px solid var(--border);
  }
  .chip {
    flex: none;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .state {
    flex: none;
    font-size: var(--text-sm);
    color: var(--text-2);
    white-space: nowrap;
  }
  .line2 {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 13px;
    line-height: 18px;
    color: var(--text-2);
  }
  .where {
    margin-right: 4px;
    color: var(--text-3);
  }
  b {
    font-weight: 600;
    color: var(--text);
  }
  .more {
    margin-left: var(--s2);
    color: var(--text-3);
  }
</style>
