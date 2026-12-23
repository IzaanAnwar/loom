<script lang="ts" module>
  import type { Work } from './types';

  /** Items read for a preview, kept for the tab's life: a preview never asks twice. */
  const cache: Record<string, Promise<Pick<Work, 'id' | 'title' | 'stage' | 'repo' | 'stage_since'> | null>> = {};
</script>

<script lang="ts">
  import { onDestroy } from 'svelte';
  import { api } from './api';
  import { clock } from './clock.svelte';
  import { agoText } from './format';
  import { live } from './live.svelte';
  import { link, workPath } from './router.svelte';
  import { STAGE_LABEL } from './stages';
  import { ui } from './ui.svelte';

  /** LOOM-574: an item id as a link that previews the item on hover or focus (title, stage, repo, since when), and
   *  opens it in the side panel on click; ⌘-click opens the full page. */
  let { id, title }: { id: string; title?: string } = $props();
  let open = $state(false);
  let item = $state<Pick<Work, 'id' | 'title' | 'stage' | 'repo' | 'stage_since'> | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onDestroy(() => clearTimeout(timer));

  function load() {
    const card = live.cards().find((c) => c.id === id);
    if (card) {
      item = card;
      return;
    }
    let p = cache[id];
    if (!p) {
      // A failed read is not kept: the next hover asks again.
      p = api.work(id).then(
        (w) => w.work,
        () => {
          delete cache[id];
          return null;
        },
      );
      cache[id] = p;
    }
    void p.then((w) => (item = w));
  }
  function show() {
    clearTimeout(timer);
    timer = setTimeout(() => {
      load();
      open = true;
    }, 250);
  }
  function hide() {
    clearTimeout(timer);
    open = false;
  }
  function click(e: MouseEvent) {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return link(e);
    e.preventDefault();
    hide();
    ui.openPeek(id);
  }
</script>

<span class="ref" role="presentation" onmouseenter={show} onmouseleave={hide}>
  <a href={workPath(id)} class="id" onclick={click} onfocus={show} onblur={hide} aria-describedby={open ? `peek-${id}` : undefined}>{id}</a
  >{#if title}<span class="t">{title}</span>{/if}
  {#if open}
    <span class="card" role="tooltip" id="peek-{id}">
      {#if item}
        <span class="h"><span class="mono">{item.id}</span><span class="stage">{STAGE_LABEL[item.stage]}</span></span>
        <span class="title">{item.title}</span>
        <span class="meta">{item.repo ?? 'no repo'}{item.stage_since ? ` · since ${agoText(item.stage_since, clock.now)}` : ''}</span>
      {:else}
        <span class="meta">Loading {id}…</span>
      {/if}
    </span>
  {/if}
</span>

<style>
  .ref {
    position: relative;
    display: inline-flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
    max-width: 100%;
  }
  .id {
    font-family: var(--mono);
    font-size: 0.92em;
    color: var(--accent-ink);
    text-decoration: none;
    white-space: nowrap;
  }
  .id:hover {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .id:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
    border-radius: 2px;
  }
  .t {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .card {
    position: absolute;
    top: calc(100% + 4px);
    left: 0;
    z-index: 30;
    display: grid;
    gap: 3px;
    width: 280px;
    padding: 8px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-raised);
    box-shadow: var(--shadow-float);
    font-size: var(--text-xs);
    color: var(--text-2);
    white-space: normal;
  }
  .h {
    display: flex;
    justify-content: space-between;
    gap: var(--s2);
  }
  .mono {
    font-family: var(--mono);
    color: var(--text);
  }
  .stage {
    color: var(--text-2);
  }
  .title {
    color: var(--text);
    font-size: var(--text-sm);
    line-height: 1.35;
  }
</style>
