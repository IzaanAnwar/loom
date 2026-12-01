<script lang="ts">
  import type { Card } from '../../../lib/hub-types';
  import Icon from '../../../lib/icons/Icon.svelte';
  import { hub, hubApi } from '../hub.svelte';

  /** A card's labels: remove one with its ×, add one by typing (the board's labels are suggested). */
  let { card }: { card: Card } = $props();

  let adding = $state(false);
  let text = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  const suggest = $derived((hub.board?.labels ?? []).filter((l) => !card.labels.includes(l)));

  async function save(labels: string[]) {
    busy = true;
    error = await hub.write(() => hubApi.edit(card.id, { labels }));
    busy = false;
  }

  /** A removed label comes back with Undo. */
  async function remove(l: string) {
    const id = card.id;
    await save(card.labels.filter((x) => x !== l));
    if (error) return;
    hub.notify(`Removed the label ${l}`, () => {
      const now = hub.card(id)?.labels ?? [];
      return hub.write(() => hubApi.edit(id, { labels: [...new Set([...now, l])] }));
    });
  }

  async function add(e: SubmitEvent) {
    e.preventDefault();
    const l = text.trim();
    if (!l) return void (adding = false);
    await save([...card.labels, l]);
    if (!error) {
      text = '';
      adding = false;
    }
  }
</script>

<div class="labels">
  {#each card.labels as l (l)}
    <span class="chip label"><Icon name="tag" size={11} />{l}<button class="x" onclick={() => remove(l)} disabled={busy} aria-label="Remove label {l}"><Icon name="close" size={10} /></button></span>
  {/each}
  {#if adding}
    <form class="add" onsubmit={add}>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="input slim" bind:value={text} list="labels-{card.id}" maxlength="32" placeholder="Label" aria-label="New label" autofocus
        onkeydown={(e) => e.key === 'Escape' && (e.preventDefault(), (adding = false))} />
      <datalist id="labels-{card.id}">{#each suggest as l (l)}<option value={l}></option>{/each}</datalist>
    </form>
  {:else}
    <button class="more" onclick={() => (adding = true)}><Icon name="plus" size={12} />Add label</button>
  {/if}
  {#if error}<span class="error" role="alert">{error}</span>{/if}
</div>

<style>
  .labels {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 8px;
  }
  /* A label reads as a tag: its icon and a soft tint. */
  .label {
    gap: 4px;
    padding-right: 0;
    border-color: transparent;
    background: var(--surface-active);
    color: var(--text-2);
  }
  .x {
    all: unset;
    position: relative;
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 3px;
    color: var(--text-3);
    cursor: pointer;
  }
  /* A 40px target around the small mark (the labels sit 8px apart, so no two targets meet). */
  .x::before {
    content: '';
    position: absolute;
    inset: -10px;
  }
  .x:hover {
    background: var(--surface-active);
    color: var(--text);
  }
  .x:focus-visible,
  .more:focus-visible {
    outline: 2px solid var(--accent);
  }
  .more {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 20px;
    padding: 0 4px;
    color: var(--text-3);
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .more:hover {
    color: var(--text);
  }
  .slim {
    width: 140px;
    min-height: 24px;
    padding: 0 6px;
    font-size: var(--text-sm);
  }
  .error {
    color: var(--red-ink);
    font-size: var(--text-xs);
  }
</style>
