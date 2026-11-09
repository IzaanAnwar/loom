<script lang="ts">
  import { dragHandle } from 'svelte-dnd-action';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import type { Horizon, PlanFit, WorkCard } from '../../lib/types';
  import { ui } from '../../lib/ui.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import PriorityIcon from '../../lib/icons/PriorityIcon.svelte';
  import RepoIcon from '../../lib/icons/RepoIcon.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import { repoName } from '../home/words';

  /** One planned item: a row the keyboard walks like a card (Enter peeks, N puts it on now). */
  let {
    card,
    draggable = false,
    fit,
    onplan,
  }: { card: WorkCard; draggable?: boolean; fit?: PlanFit; onplan: (id: string, to: Horizon) => void } = $props();

  const others = $derived((['now', 'next', 'later'] as Horizon[]).filter((h) => h !== card.horizon));
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div
  class="row"
  class:peeked={ui.peek === card.id}
  data-card={card.id}
  tabindex="0"
  role="listitem"
  aria-label="{card.id} {card.title}"
  onfocus={() => (ui.focused = card.id)}
>
  {#if draggable}
    <span class="handle" use:dragHandle aria-label="Drag {card.id} to reorder or to another horizon" title="Drag to reorder"
      ><svg viewBox="0 0 8 14" width="6" height="12" aria-hidden="true"
        ><circle cx="2" cy="2" r="1" /><circle cx="6" cy="2" r="1" /><circle cx="2" cy="7" r="1" /><circle cx="6" cy="7" r="1" /><circle
          cx="2"
          cy="12"
          r="1"
        /><circle cx="6" cy="12" r="1" /></svg
      ></span
    >
  {:else}
    <span class="handle-space"></span>
  {/if}
  <span class="pri"><PriorityIcon priority={card.priority} /></span>
  <span class="id">{card.id}</span>
  <StatusIcon state={card.state} />
  <button class="title" onclick={() => ui.openPeek(card.id)} tabindex="-1">{card.title}</button>
  <span class="facts">
    {#each card.areas.slice(0, 2) as a (a)}<span class="chip label"><span class="dot"></span>{a}</span>{/each}
    {#if card.blocked}<span class="chip critical"><Icon name="block" size={11} />blocked</span>{/if}
    {#if card.stale}<span class="stale" title="Nobody touched it for 60 days">stale</span>{/if}
    {#if fit}
      <span class="chip" title="Lanes it needs: its open sub-items, or one">{fit.size} {fit.size === 1 ? 'lane' : 'lanes'}</span>
      {#if fit.deps.length}<span class="chip" title="Waits on these first">after {fit.deps.join(', ')}</span>{/if}
      <span class="chip {fit.fits ? 'ok' : 'warning'}" data-fit={fit.fits} title="Against the builder slots free now">{fit.fits ? 'fits now' : fit.deps.length ? 'waits on deps' : 'needs more slots'}</span>
    {/if}
    {#if card.repo}<span class="repo"><RepoIcon repo={card.repo} size={13} /><span class="rn">{repoName(card.repo)}</span></span>{/if}
    <span class="when" title="Last touched">{ago(card.touched_at ?? card.created_at, clock.now)}</span>
  </span>
  <span class="acts">
    {#each others as h (h)}
      <button class="btn ghost small" onclick={() => onplan(card.id, h)} title={h === 'now' ? 'Put it on the board  N' : `Plan it for ${h}`}
        >{h === 'now' ? 'Now' : h === 'next' ? 'Next' : 'Later'}{#if h === 'now'}<kbd>N</kbd>{/if}</button
      >
    {/each}
  </span>
</div>

<style>
  .row {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 38px;
    padding: 0 var(--s2) 0 4px;
    border-bottom: 1px solid var(--line);
    background: var(--surface);
    min-width: 0;
  }
  .row:hover {
    background: var(--surface-hover);
  }
  .row:focus-visible {
    outline: none;
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .row.peeked {
    background: var(--surface-active);
  }
  .handle,
  .handle-space {
    flex: none;
    display: inline-grid;
    place-items: center;
    width: 12px;
    height: 20px;
    color: var(--text-3);
    fill: currentColor;
  }
  .handle {
    opacity: 0;
    cursor: grab;
    transition: opacity var(--fast) var(--ease);
  }
  .row:hover .handle,
  .row:focus-within .handle {
    opacity: 1;
  }
  .pri {
    flex: none;
    display: inline-flex;
    width: 16px;
  }
  .id {
    flex: none;
    width: 62px;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .title {
    all: unset;
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    cursor: pointer;
  }
  .title:hover {
    text-decoration: underline;
    text-decoration-color: var(--line-strong);
  }
  .facts {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
    min-width: 0;
  }
  .repo {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .stale {
    padding: 0 6px;
    border: 1px solid var(--line);
    border-radius: var(--radius-pill);
    color: var(--text-3);
    font-size: var(--text-xs);
    line-height: 18px;
  }
  .when {
    width: 28px;
    text-align: right;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .acts {
    display: flex;
    gap: 2px;
    flex: none;
    opacity: 0;
    transition: opacity var(--fast) var(--ease);
  }
  .row:hover .acts,
  .row:focus-within .acts {
    opacity: 1;
  }
  @media (max-width: 720px) {
    .facts .chip,
    .rn,
    .when,
    .stale,
    .acts {
      display: none;
    }
    .id {
      width: auto;
    }
  }
  @media (hover: none) {
    .acts {
      opacity: 1;
    }
  }
</style>
