<script lang="ts">
  import { flip } from 'svelte/animate';
  import { dragHandleZone, type DndEvent } from 'svelte-dnd-action';
  import type { Stage, WorkCard, WorkState } from '../../lib/types';
  import { ui } from '../../lib/ui.svelte';
  import { live } from '../../lib/live.svelte';
  import { views } from '../../lib/views.svelte';
  import BoardCard from './BoardCard.svelte';

  /** One column of one swimlane: a drop target. A drop from another column is an owner move to the state the
   *  column reads as (done without evidence asks the owner to accept it); within it, an order. */
  let {
    column,
    stages,
    into,
    cards,
    empty,
    locked = false,
  }: { column: string; stages: Stage[]; into: WorkState; cards: WorkCard[]; empty?: string; locked?: boolean } = $props();

  const reduced = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
  const flipMs = reduced ? 0 : 150;
  const PAGE = 40;
  let limit = $state(PAGE);
  let dragging = $state<WorkCard[] | null>(null);
  const items = $derived(dragging ?? cards.slice(0, limit));

  function consider(e: CustomEvent<DndEvent<WorkCard>>) {
    live.dragStarted();
    dragging = e.detail.items;
  }

  function finalize(e: CustomEvent<DndEvent<WorkCard>>) {
    const next = e.detail.items;
    dragging = null;
    live.dragEnded();
    const moved = next.find((c) => c.id === e.detail.info.id);
    if (!moved) return;
    views.place(column, next.map((c) => c.id));
    if (stages.includes(moved.stage)) return;
    if (into === 'done' && moved.stage !== 'qa_verified' && moved.stage !== 'in_prod') {
      ui.accept = { id: moved.id, title: moved.title, stage: moved.stage };
      void live.refresh();
    } else if (moved.state !== into) void live.move(moved.id, into);
  }
</script>

<div
  class="zone"
  use:dragHandleZone={{ items, flipDurationMs: flipMs, type: 'card', dropTargetStyle: {}, dropTargetClasses: ['drop'], dropFromOthersDisabled: locked }}
  onconsider={consider}
  onfinalize={finalize}
>
  {#each items as card (card.id)}
    <div animate:flip={{ duration: flipMs }}>
      <BoardCard {card} />
    </div>
  {/each}
</div>
{#if !items.length && empty}<p class="empty">{empty}</p>{/if}
{#if !dragging && cards.length > limit}
  <button class="btn ghost small more" onclick={() => (limit += 200)}>Show {cards.length - limit} more</button>
{/if}

<style>
  .zone {
    flex: 1;
    display: grid;
    align-content: start;
    gap: 6px;
    min-height: 96px;
    padding: 2px;
    border-radius: var(--radius);
    transition: background var(--fast) var(--ease);
  }
  .zone:global(.drop) {
    background: var(--accent-soft);
  }
  .empty {
    position: absolute;
    top: 4px;
    left: 4px;
    margin: 0;
    padding: 8px;
    font-size: var(--text-xs);
    color: var(--text-3);
    pointer-events: none;
  }
  .more {
    justify-self: start;
    margin: 4px 0 0;
  }
</style>
