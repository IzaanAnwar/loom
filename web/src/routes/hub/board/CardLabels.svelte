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
    <span class="chip label">{l}<button class="x" onclick={() => save(card.labels.filter((x) => x !== l))} disabled={busy} aria-label="Remove label {l}"><Icon name="close" size={10} /></button></span>
  {/each}
  {#if adding}
    <form class="add" onsubmit={add}>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="input slim" bind:value={text} list="labels-{card.id}" maxlength="32" placeholder="Label" aria-label="New label" autofocus
        onkeydown={(e) => e.key === 'Escape' && (e.preventDefault(), (adding = false))} />
      <datalist id="labels-{card.id}">{#each suggest as l (l)}<option value={l}></option>{/each}</datalist>
    </form>
  {:else}
    <button class="more" onclick={() => (adding = true)}><Icon name="plus" size={12} />{card.labels.length ? 'Add' : 'Add a label'}</button>
  {/if}
  {#if error}<span class="error" role="alert">{error}</span>{/if}
</div>

<style>
  .labels {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
  }
  .label {
    padding-right: 2px;
    color: var(--text-2);
  }
  .x {
    all: unset;
    position: relative;
    display: inline-grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border-radius: 3px;
    color: var(--text-3);
    cursor: pointer;
  }
  /* A 24px target around the small mark. */
  .x::before {
    content: '';
    position: absolute;
    inset: -4px;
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
