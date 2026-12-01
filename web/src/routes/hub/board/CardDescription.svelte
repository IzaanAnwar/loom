<script lang="ts">
  import type { Card } from '../../../lib/hub-types';
  import Markdown from '../../../lib/Markdown.svelte';
  import Icon from '../../../lib/icons/Icon.svelte';
  import MarkdownField from '../../board/MarkdownField.svelte';
  import { hub, hubApi } from '../hub.svelte';

  /** A card's description: Markdown rendered by the server's sanitiser, edited in place with a preview. */
  let { card }: { card: Card } = $props();

  let editing = $state(false);
  let text = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);

  function start() {
    text = card.description;
    error = null;
    editing = true;
  }

  async function save() {
    busy = true;
    error = await hub.write(() => hubApi.edit(card.id, { description: text }));
    busy = false;
    if (!error) editing = false;
  }

  function onkey(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      editing = false;
    }
  }
</script>

<section class="desc" aria-label="Description">
  {#if editing}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="edit" onkeydown={onkey}>
      <MarkdownField id="desc-{card.id}" label="Description" bind:value={text} rows={6} placeholder="What the customer gets, and what done looks like" onsubmit={save} sans />
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="row">
        <button class="btn primary small" onclick={save} disabled={busy}>{busy ? 'Saving…' : 'Save'}</button>
        <button class="btn ghost small" onclick={() => (editing = false)}>Cancel</button>
        <span class="faint hint">Markdown. <kbd>⌘</kbd> <kbd>Enter</kbd> saves</span>
      </div>
    </div>
  {:else if card.description}
    <div class="text"><Markdown text={card.description} /></div>
    <button class="btn ghost small edit-btn" onclick={start}><Icon name="edit" size={13} />Edit description</button>
  {:else}
    <button class="add" onclick={start}><Icon name="plus" size={13} />Add a description</button>
  {/if}
</section>

<style>
  .desc {
    display: grid;
    gap: var(--s2);
    margin-top: calc(-1 * var(--s3));
  }
  .text {
    color: var(--text-2);
    max-width: 65ch;
  }
  .edit {
    display: grid;
    gap: var(--s2);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .hint {
    margin-left: auto;
    font-size: var(--text-xs);
  }
  .edit-btn {
    justify-self: start;
    margin-left: calc(-1 * var(--s2));
    color: var(--text-3);
  }
  .add {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    justify-self: start;
    color: var(--text-3);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .add:hover {
    color: var(--text);
  }
  .add:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .error {
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
</style>
