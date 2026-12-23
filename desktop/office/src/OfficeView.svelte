<script lang="ts">
  import { onMount } from 'svelte';
  import './office.css';
  import MatePanel from './MatePanel.svelte';
  import OfficeList from './OfficeList.svelte';
  import type { Office, OfficeView as View, Player } from './office';
  import { mateOf, needsYouTotal, type Mate, type TickerLine } from './roster';
  import type { RoomTransport } from './transport';

  /** The 3D office with its toolbar, side panel, message ticker and a list view of the same room. The renderer
   *  (three.js) loads on first show, so pages that never open the office never download it. */
  let {
    transport,
    night = false,
    reduced = false,
    player,
    hour,
    frozenAt,
    onopen,
  }: {
    transport: RoomTransport;
    night?: boolean;
    reduced?: boolean;
    player?: Player;
    /** The sun's hour in the light look; the local time by default. */
    hour?: number;
    frozenAt?: number;
    onopen?: (mate: Mate) => void;
  } = $props();

  let host: HTMLDivElement;
  let office = $state.raw<Office | null>(null);
  let view = $state.raw<View | null>(null);
  let failed = $state<string | null>(null);
  let list = $state(false);
  let panelFor = $state<string | null>(null);
  // the toolbar's own switches start from the page's theme and motion setting, then follow the owner's clicks
  let dark = $derived(night);
  let calm = $derived(reduced);

  const room = $derived(view?.room ?? null);
  const panelMate = $derived(room && panelFor ? mateOf(room, panelFor) : undefined);
  const counts = $derived(
    room
      ? {
          mates: room.mates.length,
          helpers: room.mates.reduce((n, m) => n + m.helpers.length, 0),
          busy: room.mates.filter((m) => m.status === 'busy').length,
          needs: needsYouTotal(room),
        }
      : null,
  );
  const ticker = $derived(room?.ticker.slice(0, 3) ?? []);
  /** The conversation a ticker line opens: its sender's, a helper's session, else the one it was sent to. */
  const threadOf = (t: TickerLine): Mate | undefined => {
    if (!room) return undefined;
    return mateOf(room, t.from) ?? room.mates.find((m) => m.helpers.some((h) => h.handle === t.from)) ?? (t.to ? mateOf(room, t.to) : undefined);
  };

  onMount(() => {
    let stop = () => {};
    let gone = false;
    (async () => {
      try {
        const [{ Office }, { bindInput }] = await Promise.all([import('./office'), import('./input')]);
        if (gone) return;
        const o = new Office(host, {
          transport,
          night: dark,
          reduced: calm,
          player,
          hour,
          frozenAt,
          onView: (v) => (view = v),
        });
        const unbind = bindInput(o, (h) => (panelFor = h));
        office = o;
        stop = () => {
          unbind();
          o.destroy();
        };
        await o.start();
      } catch (e) {
        // no WebGL (an old GPU, a locked-down browser): the list view still shows the room
        failed = e instanceof Error ? e.message : String(e);
        list = true;
      }
    })();
    return () => {
      gone = true;
      stop();
    };
  });

  $effect(() => {
    office?.setTheme(dark);
  });
  $effect(() => {
    office?.setReduced(calm);
  });

  function select(handle: string) {
    office?.select(handle);
    panelFor = handle;
  }
  function closePanel() {
    office?.select(null);
    panelFor = null;
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex (the office takes arrows, Enter and Esc for keyboard desk moves) -->
<div class={["office", { night: dark, still: calm }]} bind:this={host} tabindex="0" role="application" aria-label="The room as an office">
  <div class="top">
    <div class="glass title">
      <b>Room</b>
      {#if counts}
        <span>{counts.mates} roommates · {counts.helpers} helpers · {counts.busy} busy</span>
        {#if counts.needs}<span class="need">{counts.needs} need you</span>{/if}
      {/if}
    </div>
    <div class="glass tools" role="toolbar" aria-label="Office">
      <button onclick={() => office?.fit()} disabled={list} title="Frame everyone (0)">Fit</button>
      <button aria-pressed={dark} onclick={() => (dark = !dark)} title="Night lamps on or off">{dark ? 'Day' : 'Night'}</button>
      <button aria-pressed={calm} onclick={() => (calm = !calm)} title="No walking or bouncing: people fade to their new place">Calm</button>
      <button aria-pressed={list} onclick={() => (list = !list)} disabled={!!failed} title="The room as a list">List</button>
      {#if !player}<span class="live" title="Reads the room as it changes"><i></i>Live</span>{/if}
    </div>
  </div>

  {#if list && room}
    <OfficeList
      {room}
      selected={view?.selected ?? null}
      onselect={select}
      onmove={(who, lot) => office?.pinTo(who, lot)}
      onunpin={(h) => office?.letLoomPlace(h)}
    />
  {/if}

  {#if room && panelMate && !list}
    <MatePanel {room} mate={panelMate} hears={office?.hearing(panelMate.handle) ?? []} onclose={closePanel} onunpin={(h) => office?.letLoomPlace(h)} {onopen} />
  {/if}

  {#if ticker.length && !list}
    <ol class="glass ticker" aria-label="Just said">
      {#each ticker as t, i (i)}
        {@render line(t, threadOf(t))}
      {/each}
    </ol>
  {/if}

  {#snippet line(t: TickerLine, thread: Mate | undefined)}
    <li class={{ ask: t.toOwner }}>
      {#if thread && onopen}
        <button type="button" title="Open the conversation with {thread.handle}" onclick={() => onopen(thread)}>
          <b>{t.from}</b><span>→ {t.to ?? 'everyone'}</span>{t.text}
        </button>
      {:else}
        <p><b>{t.from}</b><span>→ {t.to ?? 'everyone'}</span>{t.text}</p>
      {/if}
    </li>
  {/snippet}

  <div class={["glass hint", { on: !!view?.hint }]} aria-live="polite">{view?.hint ?? ''}</div>
  {#if view?.notice}
    <div class="glass toast" role="status">
      {view.notice}
      <button onclick={() => office?.dismissNotice()} aria-label="Dismiss">OK</button>
    </div>
  {/if}
  {#if view?.error || failed}
    <div class="glass toast error" role="alert">{failed ? `The 3D office can't run here (${failed}); the list shows the room.` : view?.error}</div>
  {/if}
  {#if view?.stats}
    <div class="glass hud">{view.stats.fps} fps · worst frame {view.stats.worst} ms · {view.stats.calls} draws · {view.stats.characters} people</div>
  {/if}
  <p class="help">Drag a roommate to another desk · Click for details · Double-click to zoom · Esc to put back</p>
</div>

<style>
  .office {
    position: relative;
    overflow: hidden;
    width: 100%;
    height: 100%;
    min-height: 420px;
    outline: none;
  }
  .glass {
    background: var(--o-glass);
    backdrop-filter: blur(18px) saturate(1.4);
    -webkit-backdrop-filter: blur(18px) saturate(1.4);
    box-shadow: 0 6px 22px rgba(0, 0, 0, 0.12), 0 0 0 1px var(--o-line);
    border-radius: 12px;
  }
  .top {
    position: absolute;
    left: 16px;
    right: 16px;
    top: 14px;
    z-index: 8;
    display: flex;
    justify-content: space-between;
    gap: 12px;
    pointer-events: none;
  }
  .top > * {
    pointer-events: auto;
  }
  .title {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 14px;
    color: var(--o-secondary);
  }
  .title b {
    color: var(--o-label);
    font-size: 15px;
  }
  .need {
    background: var(--o-ask-bg);
    color: #2a1400;
    font-weight: 700;
    font-size: 11.5px;
    border-radius: 999px;
    padding: 2px 8px;
  }
  .tools {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 4px;
  }
  .tools button {
    border: 0;
    background: none;
    color: var(--o-label);
    font: 600 12.5px var(--o-font);
    padding: 6px 11px;
    border-radius: 8px;
  }
  .tools button[aria-pressed='true'] {
    background: rgba(127, 127, 127, 0.18);
  }
  .tools button:disabled {
    opacity: 0.4;
  }
  .tools button:focus-visible,
  .toast button:focus-visible {
    outline: 2px solid var(--o-accent);
    outline-offset: 1px;
  }
  .live {
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 0 10px 0 6px;
    font: 600 12px var(--o-font);
    color: var(--o-secondary);
  }
  .live i {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #2bb3c4;
  }
  .ticker {
    position: absolute;
    left: 16px;
    bottom: 40px;
    z-index: 5;
    margin: 0;
    padding: 8px 12px;
    list-style: none;
    max-width: min(560px, calc(100% - 32px));
    font-size: 12.5px;
    color: var(--o-secondary);
  }
  .ticker li > * {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
    margin: 0;
    padding: 3px 4px;
    width: 100%;
    font: inherit;
    color: inherit;
    text-align: left;
    background: none;
    border: 0;
    border-radius: 6px;
  }
  .ticker button {
    cursor: pointer;
  }
  .ticker button:hover,
  .ticker button:focus-visible {
    background: var(--o-hover, rgba(127, 127, 127, 0.12));
  }
  .ticker b {
    color: var(--o-label);
    margin-right: 4px;
  }
  .ticker span {
    margin-right: 6px;
  }
  .ticker li.ask b {
    color: var(--o-ask);
  }
  .hint {
    position: absolute;
    left: 50%;
    top: 70px;
    z-index: 8;
    translate: -50% 0;
    padding: 8px 14px;
    max-width: 560px;
    font-weight: 500;
    opacity: 0;
    pointer-events: none;
  }
  .hint.on {
    opacity: 1;
  }
  .toast {
    position: absolute;
    left: 50%;
    bottom: 44px;
    z-index: 9;
    translate: -50% 0;
    display: flex;
    gap: 10px;
    align-items: center;
    padding: 9px 14px;
    max-width: 560px;
  }
  .toast.error {
    color: #b3261e;
  }
  .toast button {
    border: 0;
    border-radius: 7px;
    padding: 4px 10px;
    font: 600 12px var(--o-font);
    background: rgba(127, 127, 127, 0.16);
    color: var(--o-label);
  }
  .hud {
    position: absolute;
    right: 16px;
    bottom: 40px;
    z-index: 5;
    padding: 6px 10px;
    font: 500 11.5px var(--o-font);
    font-variant-numeric: tabular-nums;
  }
  .help {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 12px;
    z-index: 4;
    margin: 0;
    text-align: center;
    font-size: 11.5px;
    color: var(--o-tertiary);
    pointer-events: none;
  }
</style>
