<script lang="ts">
  import type { Card, CardLink, CardStory } from '../../../lib/hub-types';
  import Icon from '../../../lib/icons/Icon.svelte';
  import { hub, hubApi } from '../hub.svelte';
  import ColumnIcon from './ColumnIcon.svelte';

  /** Links between cards, shown on both: this card blocks another, is blocked by one, or relates to one. A block
   *  holds until the blocking card ships. */
  let { card }: { card: Card } = $props();

  const KIND: Record<CardLink['kind'], string> = { blocks: 'Blocks', blocked_by: 'Blocked by', relates: 'Relates to' };
  let adding = $state(false);
  let kind = $state<CardLink['kind']>('blocked_by');
  let other = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  const linked = $derived(new Set(card.links.map((l) => l.card)));
  const choices = $derived((hub.board?.cards ?? []).filter((c) => c.id !== card.id && !linked.has(c.id)));

  /** A link shows on both cards, so the board is read again after one. */
  async function run(w: () => Promise<CardStory>) {
    busy = true;
    error = await hub.write(w, { board: true });
    busy = false;
    return !error;
  }

  /** A removed link comes back with Undo, the same kind as before. */
  async function remove(l: CardLink) {
    const id = card.id;
    if (!(await run(() => hubApi.unlink(id, l.card)))) return;
    hub.notify(`Removed the link to ${l.card}`, () => hub.write(() => hubApi.link(id, { kind: l.kind, card: l.card }), { board: true }));
  }

  async function add(e: SubmitEvent) {
    e.preventDefault();
    if (!other) return;
    if (await run(() => hubApi.link(card.id, { kind, card: other }))) {
      adding = false;
      other = '';
    }
  }
</script>

<section class="links" aria-labelledby="ln-{card.id}">
  <h3 class="section-title" id="ln-{card.id}">Linked cards {#if card.links.length}<span class="count">{card.links.length}</span>{/if}</h3>
  {#if card.links.length}
    <ul class="rows">
      {#each card.links as l (l.card)}
        {@const c = hub.card(l.card)}
        <li>
          <span class="kind" class:blocked={l.kind === 'blocked_by' && !l.done}>{KIND[l.kind]}</span>
          {#if c}<ColumnIcon column={c.column} />{/if}
          <button class="open" onclick={() => hub.open(l.card)} disabled={!c}><span class="key">{l.card}</span> {l.title}</button>
          {#if l.done}<span class="faint small">Shipped</span>{/if}
          <button class="btn ghost small icon x" onclick={() => remove(l)} disabled={busy} aria-label="Remove the link to {l.card}" title="Remove link"><Icon name="close" size={12} /></button>
        </li>
      {/each}
    </ul>
  {/if}
  {#if adding}
    <form class="add" onsubmit={add}>
      <select class="input slim" bind:value={kind} aria-label="Link kind">
        <option value="blocked_by">Blocked by</option>
        <option value="blocks">Blocks</option>
        <option value="relates">Relates to</option>
      </select>
      <select class="input slim grow" bind:value={other} aria-label="Card to link">
        <option value="">Choose a card</option>
        {#each choices as c (c.id)}<option value={c.id}>{c.id} {c.title}</option>{/each}
      </select>
      <button class="btn primary small" disabled={busy || !other}>Link</button>
      <button type="button" class="btn ghost small" onclick={() => (adding = false)}>Cancel</button>
    </form>
  {:else}
    <button class="more" onclick={() => (adding = true)}><Icon name="plus" size={12} />Link a card</button>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

<style>
  .links {
    display: grid;
    gap: var(--s2);
  }
  .rows {
    margin: 0;
    padding: 0;
    list-style: none;
    border-top: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  /* One row height with the panel's module rows: 40px. */
  .rows li {
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: 6px var(--s2);
    min-height: 40px;
    padding: 4px 0;
    border-bottom: 1px solid var(--line);
  }
  /* The remove mark: 32px drawn, 40px to hit. */
  .x {
    position: relative;
    width: 32px;
    height: 32px;
  }
  .x::before {
    content: '';
    position: absolute;
    inset: -4px;
  }
  .kind {
    flex: none;
    width: 76px;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .kind.blocked {
    color: var(--red-ink);
    font-weight: 600;
  }
  .open {
    all: unset;
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    cursor: pointer;
  }
  .open:hover:not(:disabled) {
    text-decoration: underline;
  }
  .open:focus-visible,
  .more:focus-visible {
    outline: 2px solid var(--accent);
  }
  .small {
    font-size: var(--text-xs);
  }
  .add {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .slim {
    width: auto;
    min-height: 26px;
    padding: 0 22px 0 6px;
    font-size: var(--text-sm);
  }
  .grow {
    flex: 1;
    min-width: 160px;
  }
  .more {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    justify-self: start;
    color: var(--text-3);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .more:hover {
    color: var(--text);
  }
  .error {
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
</style>
