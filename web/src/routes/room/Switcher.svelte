<script lang="ts">
  import { onMount } from 'svelte';
  import { fuzzy } from '../../lib/fuzzy';
  import { navigate } from '../../lib/router.svelte';
  import type { Place } from './room';

  /** ⌘K in the room: jump to any place in it (your desk threads, items, agent channels) by a few letters. */
  let { places, onclose }: { places: Place[]; onclose: () => void } = $props();

  let q = $state('');
  let at = $state(0);
  let input: HTMLInputElement | undefined = $state();
  const hits = $derived(
    q.trim()
      ? places
          .map((p) => ({ p, s: Math.max(fuzzy(q.trim(), p.label), fuzzy(q.trim(), `${p.hint} ${p.label}`) - 5) }))
          .filter((x) => x.s >= 0)
          .sort((a, b) => b.s - a.s)
          .slice(0, 12)
          .map((x) => x.p)
      : places.slice(0, 12),
  );
  $effect(() => {
    void q;
    at = 0;
  });
  onMount(() => input?.focus());

  function go(p: Place | undefined) {
    if (!p) return;
    onclose();
    navigate(p.href);
  }
  function keydown(e: KeyboardEvent) {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      at = (at + (e.key === 'ArrowDown' ? 1 : hits.length - 1)) % Math.max(1, hits.length);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      go(hits[at]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onclose();
    }
  }
</script>

<div class="scrim" role="presentation" onclick={onclose}></div>
<div class="switcher" role="dialog" aria-modal="true" aria-label="Jump to" data-switcher>
  <input bind:this={input} bind:value={q} onkeydown={keydown} placeholder="Jump to a session, an item or a channel" aria-label="Jump to" aria-controls="switch-list" aria-activedescendant={hits[at] ? `sw-${at}` : undefined} />
  <ul id="switch-list" role="listbox" aria-label="Places">
    {#each hits as p, i (p.href)}
      <li id="sw-{i}" role="option" aria-selected={i === at}>
        <button class:on={i === at} onmousemove={() => (at = i)} onclick={() => go(p)}>
          <span class="g">{p.group}</span><span class="l">{p.label}</span><span class="h">{p.hint}</span>
          {#if p.badge}<span class="b">{p.badge}</span>{/if}
        </button>
      </li>
    {:else}
      <li class="none">Nothing in the room is called that.</li>
    {/each}
  </ul>
  <p class="keys">↑↓ to move · Enter to open · Esc to close</p>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 40;
    background: var(--scrim);
  }
  .switcher {
    position: fixed;
    top: 12vh;
    left: 50%;
    z-index: 41;
    display: grid;
    width: min(560px, calc(100vw - 32px));
    transform: translateX(-50%);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-raised);
    box-shadow: var(--shadow-float);
    overflow: hidden;
  }
  input {
    min-height: 44px;
    padding: 0 var(--s4);
    border: 0;
    border-bottom: 1px solid var(--line);
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: var(--text-md);
    outline: none;
  }
  ul {
    display: grid;
    max-height: 50vh;
    margin: 0;
    padding: 4px;
    overflow: auto;
    list-style: none;
  }
  button {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    width: 100%;
    min-width: 0;
    padding: 6px var(--s3);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    text-align: left;
    cursor: pointer;
  }
  button.on {
    background: var(--surface-active);
  }
  .g {
    flex: none;
    width: 6ch;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .l {
    flex: none;
    max-width: 50%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .h {
    flex: 1;
    min-width: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .b {
    flex: none;
    min-width: 18px;
    padding: 0 5px;
    border-radius: var(--radius-pill);
    background: var(--surface-sunken);
    font-size: var(--text-xs);
    text-align: center;
  }
  .none,
  .keys {
    margin: 0;
    padding: 8px var(--s3);
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .keys {
    border-top: 1px solid var(--line);
  }
</style>
