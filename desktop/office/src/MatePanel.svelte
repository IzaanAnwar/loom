<script lang="ts">
  import type { Mate, Room } from './roster';

  /** The side panel for the selected roommate: status and action in plain words, questions waiting on the owner,
   *  helpers by kind and item, who it hears first, and the desk's pin. */
  let {
    room,
    mate,
    hears,
    onclose,
    onunpin,
    onopen,
  }: {
    room: Room;
    mate: Mate;
    hears: string[];
    onclose: () => void;
    onunpin: (handle: string) => void;
    onopen?: (mate: Mate) => void;
  } = $props();

  const vendor = $derived(mate.runtime === 'codex' ? 'Codex' : mate.runtime === 'claude' ? 'Claude Code' : '');
  const since = $derived(mate.since ? new Date(mate.since).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : '');
  const recent = $derived(room.ticker.filter((t) => t.from.split('/')[0] === mate.handle || t.to === mate.handle));
  const status = (s: string) => (s === 'busy' ? 'Busy' : s === 'idle' ? 'Idle' : s === 'quiet' ? 'Quiet' : 'Here');
</script>

<aside class="panel" aria-label={`${mate.handle}'s desk`}>
  <button class="close" onclick={onclose} aria-label="Close the panel">Close</button>
  <header>
    <span class="swatch" style:background={mate.hue}></span>
    <h2>{mate.handle}</h2>
    {#if vendor}<span class="muted">{vendor}</span>{/if}
  </header>
  <p class="row"><b>{status(mate.status)}</b>{since ? ` since ${since}` : ''}{mate.action ? ` · ${mate.action}` : ''}</p>
  {#if mate.needsYou}
    <p class="row ask">{mate.needsYou} question{mate.needsYou === 1 ? '' : 's'} wait on you</p>
  {/if}
  {#if mate.work.length}
    <h3>Items</h3>
    <div class="chips">{#each mate.work as w (w)}<span>{w}</span>{/each}</div>
  {/if}
  <h3>Helpers at the desk</h3>
  {#if mate.helpers.length}
    <ul class="plain">
      {#each mate.helpers as h (h.handle)}<li>{h.name} · {h.kind}{h.item ? ` · ${h.item}` : ''}</li>{/each}
    </ul>
  {:else}
    <p class="muted">None</p>
  {/if}
  <h3>Hears first</h3>
  {#if hears.length}
    <ol class="hear">{#each hears.slice(0, 3) as h (h)}<li>{h}</li>{/each}</ol>
  {:else}
    <p class="muted">Nobody else is in the room</p>
  {/if}
  {#if recent.length}
    <h3>Just now</h3>
    {#each recent as m, i (i)}
      <div class="msg"><b>{m.from} → {m.to ?? 'everyone'}</b><div>{m.text}</div></div>
    {/each}
  {/if}
  <div class="actions">
    {#if onopen}<button class="primary" onclick={() => onopen?.(mate)}>Open conversation</button>{/if}
    {#if mate.desk.pinned}<button onclick={() => onunpin(mate.handle)}>Let loom place it</button>{/if}
  </div>
</aside>

<style>
  .panel {
    position: absolute;
    right: 16px;
    top: 70px;
    bottom: 16px;
    width: 320px;
    z-index: 7;
    padding: 18px;
    overflow: auto;
    background: var(--o-glass);
    backdrop-filter: blur(18px) saturate(1.4);
    -webkit-backdrop-filter: blur(18px) saturate(1.4);
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.14), 0 0 0 1px var(--o-line);
    border-radius: 14px;
  }
  header {
    display: flex;
    align-items: center;
    gap: 9px;
  }
  .swatch {
    width: 14px;
    height: 14px;
    border-radius: 50%;
  }
  h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 650;
  }
  h3 {
    font: 600 11px var(--o-font);
    color: var(--o-tertiary);
    margin: 16px 0 6px;
  }
  .row {
    margin: 8px 0 0;
    color: var(--o-secondary);
  }
  .row b {
    color: var(--o-label);
  }
  .ask {
    color: var(--o-ask);
    font-weight: 600;
  }
  .muted {
    color: var(--o-secondary);
    font-size: 12px;
    margin: 0;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .chips span {
    font: 500 11px var(--o-font);
    font-variant-numeric: tabular-nums;
    background: rgba(127, 127, 127, 0.13);
    border-radius: 6px;
    padding: 2px 7px;
    color: var(--o-secondary);
  }
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
    color: var(--o-secondary);
  }
  .hear {
    margin: 0;
    padding-left: 18px;
    color: var(--o-label);
  }
  .msg {
    padding: 8px 0;
    border-top: 1px solid var(--o-line);
    font-size: 12.5px;
    color: var(--o-secondary);
  }
  .msg b {
    color: var(--o-label);
    font-size: 12px;
  }
  .actions {
    display: flex;
    gap: 8px;
    margin-top: 14px;
    flex-wrap: wrap;
  }
  button {
    border: 0;
    border-radius: 8px;
    font: 600 13px var(--o-font);
    padding: 8px 14px;
    background: rgba(127, 127, 127, 0.14);
    color: var(--o-label);
  }
  button.primary {
    background: var(--o-accent);
    color: #fff;
  }
  .close {
    position: absolute;
    right: 12px;
    top: 12px;
    padding: 5px 10px;
    font-weight: 500;
    font-size: 12px;
  }
  button:focus-visible {
    outline: 2px solid var(--o-accent);
    outline-offset: 2px;
  }
</style>
