<script lang="ts">
  import { tick } from 'svelte';
  import { live } from '../lib/live.svelte';
  import { link, route } from '../lib/router.svelte';
  import { theme, cycleTheme } from '../lib/theme.svelte';
  import { ui } from '../lib/ui.svelte';
  import { views } from '../lib/views.svelte';
  import Icon from '../lib/icons/Icon.svelte';
  import { PAGES } from '../lib/nav';

  const NAV = PAGES.filter((p) => p.place === 'main');
  const MORE = PAGES.filter((p) => p.place === 'more');
  let more = $state(false);
  /** On a phone the views fold into this menu (CER-309: the bar ran off the screen). */
  const menu = $derived(ui.nav);
  let menuBtn: HTMLButtonElement | undefined = $state();
  $effect(() => {
    void route.path;
    ui.nav = false;
  });
  async function openMenu() {
    ui.nav = !ui.nav;
    await tick();
    if (ui.nav) document.querySelector<HTMLElement>('#views-nav a')?.focus();
  }
  /** Esc closes an open menu before any page's own Esc (the room's marks a channel read) and returns focus. */
  function onKey(e: KeyboardEvent) {
    if (!ui.nav || e.key !== 'Escape') return;
    e.preventDefault();
    e.stopImmediatePropagation();
    ui.nav = false;
    menuBtn?.focus();
  }
  $effect(() => {
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });

  const viewId = $derived(new URLSearchParams(route.search).get('view'));
  const current = $derived.by(() => {
    const p = route.path;
    if (p.startsWith('/board') && viewId) return '';
    if (p.startsWith('/work') || p.startsWith('/board')) return '/board';
    if (p.startsWith('/decisions') || p.startsWith('/needs') || p.startsWith('/now')) return '/now';
    if (p.startsWith('/runs') || p.startsWith('/agents') || p.startsWith('/sessions')) return '/team';
    if (p.startsWith('/kpi')) return '/insights';
    if (p.startsWith('/releases')) return '/train';
    if (p.startsWith('/my') || p.startsWith('/planned')) return '/board';
    if (p.startsWith('/overview')) return '/';
    if (p.startsWith('/learning')) return '/mistakes';
    if (p.startsWith('/review')) return '/settings';
    return PAGES.find((n) => n.href !== '/' && p.startsWith(n.href))?.href ?? (p === '/' ? '/' : '');
  });

  const needs = $derived(live.home?.needs_me.count ?? 0);
  const lost = $derived(live.agents.filter((a) => a.exec_state === 'lost' || a.exec_state === 'interrupted').length);
  const running = $derived(live.agents.filter((a) => ['running', 'validating'].includes(a.exec_state)).length);

  function viewHref(v: { id: string; filters: Record<string, string>; group: string; layout: string }) {
    const q = new URLSearchParams({ view: v.id, layout: v.layout, group: v.group, ...v.filters });
    return `/board?${q}`;
  }
</script>

<aside class="side" class:menu-on={menu} aria-label="Navigation">
  <div class="top">
    <a class="brand" href="/" onclick={link} aria-label="loom home">
      <span class="mark" aria-hidden="true"><Icon name="loom" size={14} /></span>
      <span class="word">loom</span>
    </a>
    <span class="grow"></span>
    <button class="btn ghost icon small tip search" onclick={() => (ui.palette = true)} aria-label="Search and commands (⌘K)" title="Search and commands  ⌘K"
      ><Icon name="search" size={15} /></button
    >
    <button bind:this={menuBtn} class="btn ghost small menu-btn" onclick={openMenu} aria-expanded={menu} aria-controls="views-nav" aria-label="Menu{needs ? `, ${needs} waiting on you` : ''}">
      <Icon name={menu ? 'close' : 'list'} size={15} /><span>Menu</span>{#if needs}<span class="badge hot" aria-hidden="true">{needs}</span>{/if}
    </button>
    <button class="btn ghost icon small tip" onclick={() => (ui.create = /^\/(planned|roadmap)/.test(route.path) ? { state: 'backlog', horizon: 'next' } : { state: 'todo' })} aria-label="New item (C)" title="New item  C"
      ><Icon name="plus" size={15} /></button
    >
  </div>

  <nav aria-label="Views" id="views-nav">
    {#each NAV as n (n.href)}
      <a href={n.href} class:on={current === n.href} aria-current={current === n.href ? 'page' : undefined} onclick={link} title={n.label}>
        <Icon name={n.icon} size={15} />
        <span class="label">{n.label}</span>
        {#if n.href === '/now' && needs}
          <span class="badge hot" title="{needs} waiting on you" aria-label="{needs} waiting on you">{needs}</span>
        {:else if n.href === '/team' && lost}
          <span class="badge bad" title="{lost} stopped with no reply" aria-label="{lost} stopped with no reply">{lost}</span>
        {:else if n.href === '/team' && running}
          <span class="badge" title="{running} agents working" aria-label="{running} agents working">{running}</span>
        {/if}
      </a>
    {/each}
    <button class="more-btn" aria-expanded={more || MORE.some((n) => n.href === current)} onclick={() => (more = !more)}>
      <Icon name="list" size={15} /><span class="label">More</span>
    </button>
    {#if more || MORE.some((n) => n.href === current)}
      {#each MORE as n (n.href)}
        <a class="sub" href={n.href} class:on={current === n.href} aria-current={current === n.href ? 'page' : undefined} onclick={link} title={n.label}>
          <Icon name={n.icon} size={15} />
          <span class="label">{n.label}</span>
        </a>
      {/each}
    {/if}
  </nav>

  <div class="group">
    <span class="group-h">Views</span>
    <nav aria-label="Saved views">
      {#each views.saved as v (v.id)}
        <a href={viewHref(v)} class:on={viewId === v.id} onclick={link} title={v.name}>
          <Icon name={v.layout === 'list' ? 'list' : 'view'} size={15} />
          <span class="label">{v.name}</span>
        </a>
      {:else}
        <p class="hint">Filter the board, then Save view.</p>
      {/each}
    </nav>
  </div>

  <div class="foot">
    {#if !live.connected && live.board}
      <span class="offline" role="status" title="The live stream is reconnecting"><span class="dot"></span><span class="label">Reconnecting</span></span>
    {/if}
    <button class="btn ghost small foot-btn" onclick={cycleTheme} title="Theme: {theme.mode}" aria-label="Theme: {theme.mode}">
      <Icon name={theme.mode === 'dark' ? 'moon' : 'sun'} size={14} /><span class="label">{theme.mode === 'system' ? 'System theme' : theme.mode === 'dark' ? 'Dark' : 'Light'}</span>
    </button>
    <button class="btn ghost small foot-btn" onclick={() => (ui.help = true)} title="Keyboard shortcuts  ?" aria-label="Keyboard shortcuts">
      <kbd>?</kbd><span class="label">Shortcuts</span>
    </button>
  </div>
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
  nav {
    display: grid;
    gap: 1px;
  }
  nav a {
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
  nav a:hover {
    text-decoration: none;
    background: var(--surface-hover);
    color: var(--text);
  }
  nav a.on {
    background: var(--surface-active);
    color: var(--text);
  }
  .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .badge {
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
  .badge.hot {
    color: var(--on-accent);
    background: var(--accent);
  }
  .badge.bad {
    color: var(--red-ink);
    background: var(--red-soft);
  }
  .group {
    display: grid;
    gap: 2px;
  }
  .group-h {
    padding: 0 var(--s2);
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-3);
  }
  .hint {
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
  .foot-btn {
    justify-content: flex-start;
    text-align: left;
    gap: var(--s2);
    height: 28px;
    padding: 0 var(--s2);
    font-weight: 500;
  }
  .offline {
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
    .word,
    .label,
    .group-h,
    .hint {
      display: none;
    }
    nav a,
    .foot-btn {
      justify-content: center;
      width: 32px;
      padding: 0;
    }
    .badge {
      position: absolute;
      top: -2px;
      right: -4px;
      min-width: 14px;
      padding: 0 3px;
      line-height: 14px;
      font-size: 9px;
    }
    .offline {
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
    .top .btn:not(.search):not(.menu-btn),
    .group,
    .foot {
      display: none;
    }
    .menu-btn {
      display: inline-flex;
      gap: 6px;
    }
    #views-nav {
      display: none;
    }
    .menu-on #views-nav {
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
    .badge {
      margin-left: 2px;
    }
  }
  .more-btn {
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
  .more-btn:hover {
    background: var(--control-bg);
  }
</style>
