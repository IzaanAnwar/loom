<script lang="ts">
  import { tick, type Snippet } from 'svelte';
  import Icon from '../lib/icons/Icon.svelte';

  /** The left sidebar's frame, shared by the laptop board and the team hub: brand, the caller's tools, its navs,
   *  its footer. At half width it folds to an icon rail; on a phone the navs fold into the Menu button. */
  let {
    home = '/',
    tag,
    menu = $bindable(false),
    menuBadge = 0,
    onhome,
    tools,
    children,
    foot,
  }: {
    home?: string;
    tag?: string;
    menu?: boolean;
    menuBadge?: number;
    onhome?: (e: MouseEvent) => void;
    tools?: Snippet;
    children: Snippet;
    foot?: Snippet;
  } = $props();

  let menuBtn: HTMLButtonElement | undefined = $state();
  /** Esc closes an open menu before any page's own Esc and returns focus. */
  function onKey(e: KeyboardEvent) {
    if (!menu || e.key !== 'Escape') return;
    e.preventDefault();
    e.stopImmediatePropagation();
    menu = false;
    menuBtn?.focus();
  }
  $effect(() => {
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });
  async function toggle() {
    menu = !menu;
    await tick();
    if (menu) document.querySelector<HTMLElement>('.side .navs a')?.focus();
  }
</script>

<aside class="side" class:menu-on={menu} aria-label="Navigation">
  <div class="top">
    <a class="brand" href={home} onclick={onhome} aria-label="loom home">
      <span class="mark" aria-hidden="true"><Icon name="loom" size={14} /></span>
      <span class="word">loom</span>
      {#if tag}<span class="word tag">{tag}</span>{/if}
    </a>
    <span class="grow"></span>
    {@render tools?.()}
    <button bind:this={menuBtn} class="btn ghost small menu-btn" onclick={toggle} aria-expanded={menu} aria-controls="side-navs" aria-label="Menu{menuBadge ? `, ${menuBadge} waiting on you` : ''}">
      <Icon name={menu ? 'close' : 'list'} size={15} /><span>Menu</span>{#if menuBadge}<span class="badge hot" aria-hidden="true">{menuBadge}</span>{/if}
    </button>
  </div>

  <div class="navs" id="side-navs">{@render children()}</div>

  {#if foot}<div class="foot">{@render foot()}</div>{/if}
</aside>

<style>
  .side {
    display: flex;
    flex-direction: column;
    gap: var(--s4);
    min-height: 0;
    padding: var(--s2);
    background: var(--surface-side);
    border-right: 1px solid var(--line);
    overflow-y: auto;
  }
  .top {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 2px 0 0 4px;
  }
  .grow {
    flex: 1;
  }
  .brand {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    color: var(--text);
    font-weight: 600;
    font-size: var(--text-md);
    letter-spacing: -0.01em;
  }
  .brand:hover {
    text-decoration: none;
  }
  .mark {
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: var(--radius-sm);
    background: var(--accent);
    color: var(--on-accent);
  }
  .navs {
    display: grid;
    gap: var(--s4);
  }
  .side :global(nav) {
    display: grid;
    gap: 1px;
  }
  .side :global(nav a) {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 28px;
    padding: 0 var(--s2);
    border-radius: var(--radius);
    color: var(--text-2);
    font-weight: 500;
    transition:
      background var(--fast) var(--ease),
      color var(--fast) var(--ease);
  }
  .side :global(nav a:hover) {
    text-decoration: none;
    background: var(--surface-hover);
    color: var(--text);
  }
  .side :global(nav a.on) {
    background: var(--surface-active);
    color: var(--text);
  }
  .side :global(.label) {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .side :global(.badge) {
    min-width: 18px;
    padding: 0 5px;
    border-radius: var(--radius-pill);
    font-size: var(--text-xs);
    font-weight: 600;
    line-height: 17px;
    text-align: center;
    font-variant-numeric: tabular-nums;
    color: var(--text-2);
    background: var(--surface-active);
  }
  .side :global(.badge.hot) {
    color: var(--on-accent);
    background: var(--accent);
  }
  .side :global(.badge.bad) {
    color: var(--red-ink);
    background: var(--red-soft);
  }
  .side :global(.group) {
    display: grid;
    gap: 2px;
  }
  .side :global(.group-h) {
    padding: 0 var(--s2);
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-3);
  }
  .side :global(.hint) {
    margin: 0;
    padding: 2px var(--s2);
    font-size: var(--text-xs);
    color: var(--text-3);
  }
  .foot {
    margin-top: auto;
    display: grid;
    gap: 1px;
  }
  .side :global(.foot-btn) {
    justify-content: flex-start;
    text-align: left;
    gap: var(--s2);
    height: 28px;
    padding: 0 var(--s2);
    font-weight: 500;
  }
  .side :global(.offline) {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 0 var(--s2);
    height: 24px;
    font-size: var(--text-xs);
    color: var(--amber-ink);
  }

  /* Half width: an icon rail, so the board keeps its room next to Claude Code. */
  @media (max-width: 1199px) and (min-width: 721px) {
    .side {
      align-items: center;
      padding: var(--s2) 6px;
    }
    .top {
      flex-direction: column;
      padding: 0;
      gap: var(--s2);
    }
    .side :global(.word),
    .side :global(.label),
    .side :global(.group-h),
    .side :global(.hint) {
      display: none;
    }
    .side :global(nav a),
    .side :global(.foot-btn) {
      justify-content: center;
      width: 32px;
      padding: 0;
    }
    .side :global(.badge) {
      position: absolute;
      top: -2px;
      right: -4px;
      min-width: 14px;
      padding: 0 3px;
      line-height: 14px;
      font-size: 9px;
    }
    .side :global(.offline) {
      justify-content: center;
      padding: 0;
    }
  }

  .menu-btn {
    display: none;
  }
  @media (max-width: 720px) {
    .side {
      position: relative;
      flex-direction: row;
      align-items: center;
      gap: var(--s2);
      padding: 6px var(--s2);
      border-right: 0;
      border-bottom: 1px solid var(--line);
      overflow: visible;
    }
    .top {
      flex: 1;
      padding: 0;
    }
    .top :global(.btn:not(.search):not(.menu-btn)),
    .side :global(.group),
    .foot {
      display: none;
    }
    .menu-btn {
      display: inline-flex;
      gap: 6px;
    }
    .navs {
      display: none;
    }
    .menu-on .navs {
      display: grid;
      position: absolute;
      top: 100%;
      left: 0;
      right: 0;
      z-index: 30;
      max-height: calc(100vh - 56px);
      overflow-y: auto;
      padding: var(--s2);
      background: var(--surface-side);
      border-bottom: 1px solid var(--line);
      box-shadow: var(--shadow-float);
    }
    .side :global(.badge) {
      margin-left: 2px;
    }
  }
  .side :global(.more-btn) {
    display: flex;
    align-items: center;
    justify-content: flex-start;
    text-align: left;
    gap: 8px;
    width: 100%;
    padding: 5px 8px;
    border: 0;
    background: none;
    color: var(--text-2, var(--text));
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
    border-radius: var(--radius);
  }
  .side :global(.more-btn:hover) {
    background: var(--control-bg);
  }

  .tag {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 500;
  }
</style>
