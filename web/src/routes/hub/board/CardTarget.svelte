<script lang="ts">
  import type { Card } from '../../../lib/hub-types';
  import Icon from '../../../lib/icons/Icon.svelte';
  import { day, hub, hubApi } from '../hub.svelte';

  /** The card's target date as a trigger like the panel's other fields ("Dec 12"), opening a small popover with a
   *  date field. It saves once, when the popover closes (Done, Enter, or focus leaving it), and only a changed,
   *  whole date from the year 2000 on: a half-typed year never reaches the server. Esc closes without saving. */
  let { card, onerror }: { card: Card; onerror: (e: string | null) => void } = $props();

  let open = $state(false);
  let draft = $state('');
  let problem = $state<string | null>(null);
  let trigger = $state<HTMLButtonElement>();

  function show() {
    draft = card.target_date ?? '';
    problem = null;
    open = true;
  }

  /** A whole YYYY-MM-DD from 2000 on, '' to clear, or null when it is no such date. */
  function valid(v: string): string | null {
    if (v === '') return '';
    const m = /^(\d{4})-\d{2}-\d{2}$/.exec(v);
    return m && Number(m[1]) >= 2000 && !Number.isNaN(Date.parse(`${v}T00:00:00Z`)) ? v : null;
  }

  /** Closes the popover; `save` writes the draft when it is a valid change. An invalid draft on Done stays open
   *  and says why; one left by focus moving away is dropped. */
  async function close(save: boolean, stay = false) {
    if (!open) return;
    const v = save ? valid(draft) : null;
    if (save && v === null && stay) {
      problem = 'Pick a whole date from the year 2000 on';
      return;
    }
    open = false;
    if (stay) trigger?.focus();
    if (v === null || v === (card.target_date ?? '')) return;
    onerror(await hub.write(() => hubApi.edit(card.id, { target_date: v || null })));
  }

  function out(e: FocusEvent) {
    if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) void close(true);
  }

  function keys(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      void close(false, true);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      void close(true, true);
    }
  }
</script>

<span class="target" onfocusout={out}>
  <button bind:this={trigger} class="input slim trigger" aria-haspopup="dialog" aria-expanded={open} aria-label="Target date" onclick={() => (open ? close(true) : show())}
    ><span class:faint={!card.target_date}>{card.target_date ? day(card.target_date) : 'No target'}</span><span class="chev"><Icon name="down" size={14} /></span></button
  >
  {#if open}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div class="pop" role="dialog" aria-label="Target date" tabindex="-1" onkeydown={keys}>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="input" type="date" min="2000-01-01" max="2999-12-31" bind:value={draft} aria-label="Target date" aria-invalid={!!problem} autofocus
        oninput={() => (problem = null)} />
      {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
      <div class="row">
        {#if card.target_date}<button type="button" class="btn ghost small" onclick={() => ((draft = ''), close(true, true))}>Clear</button>{/if}
        <span class="grow"></span>
        <button type="button" class="btn ghost small" onclick={() => close(false, true)}>Cancel</button>
        <button type="button" class="btn primary small" onclick={() => close(true, true)}>Done</button>
      </div>
    </div>
  {/if}
</span>

<style>
  .target {
    position: relative;
    display: inline-flex;
  }
  /* The same quiet control as the panel's selects: its chevron sits where theirs does. */
  .trigger {
    position: relative;
    display: inline-flex;
    align-items: center;
    text-align: left;
    cursor: pointer;
  }
  .chev {
    position: absolute;
    right: 4px;
    top: 50%;
    display: inline-flex;
    color: var(--text-2);
    transform: translateY(-50%);
  }
  .faint {
    color: var(--text-3);
  }
  .pop {
    position: absolute;
    top: calc(100% + 4px);
    left: 0;
    z-index: 5;
    display: grid;
    gap: var(--s2);
    width: 248px;
    padding: var(--s3);
    border-radius: var(--radius);
    background: var(--surface-raised);
    box-shadow: var(--shadow-overlay);
    transform-origin: top left;
    animation: pop 120ms cubic-bezier(0.23, 1, 0.32, 1);
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: scale(0.95);
    }
  }
  .pop:focus {
    outline: none;
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .grow {
    flex: 1;
  }
  .problem {
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-xs);
  }
</style>
