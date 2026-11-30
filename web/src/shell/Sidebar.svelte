<script lang="ts">
  import { live } from '../lib/live.svelte';
  import { link, route } from '../lib/router.svelte';
  import { theme, cycleTheme } from '../lib/theme.svelte';
  import { ui } from '../lib/ui.svelte';
  import { views } from '../lib/views.svelte';
  import Icon from '../lib/icons/Icon.svelte';
  import { PAGES } from '../lib/nav';
  import SideShell from './SideShell.svelte';

  const NAV = PAGES.filter((p) => p.place === 'main');
  const MORE = PAGES.filter((p) => p.place === 'more');
  let more = $state(false);
  $effect(() => {
    void route.path;
    ui.nav = false;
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

<SideShell home="/" onhome={link} bind:menu={ui.nav} menuBadge={needs}>
  {#snippet tools()}
    <button class="btn ghost icon small tip search" onclick={() => (ui.palette = true)} aria-label="Search and commands (⌘K)" title="Search and commands  ⌘K"
      ><Icon name="search" size={15} /></button
    >
    <button class="btn ghost icon small tip" onclick={() => (ui.create = /^\/(planned|roadmap)/.test(route.path) ? { state: 'backlog', horizon: 'next' } : { state: 'todo' })} aria-label="New item (C)" title="New item  C"
      ><Icon name="plus" size={15} /></button
    >
  {/snippet}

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

  {#snippet foot()}
    {#if !live.connected && live.board}
      <span class="offline" role="status" title="The live stream is reconnecting"><span class="dot"></span><span class="label">Reconnecting</span></span>
    {/if}
    <button class="btn ghost small foot-btn" onclick={cycleTheme} title="Theme: {theme.mode}" aria-label="Theme: {theme.mode}">
      <Icon name={theme.mode === 'dark' ? 'moon' : 'sun'} size={14} /><span class="label">{theme.mode === 'system' ? 'System theme' : theme.mode === 'dark' ? 'Dark' : 'Light'}</span>
    </button>
    <button class="btn ghost small foot-btn" onclick={() => (ui.help = true)} title="Keyboard shortcuts  ?" aria-label="Keyboard shortcuts">
      <kbd>?</kbd><span class="label">Shortcuts</span>
    </button>
  {/snippet}
</SideShell>
