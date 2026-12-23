<script lang="ts">
  import { onMount, type Component } from 'svelte';
  import Icon, { type IconName } from '../../lib/icons/Icon.svelte';
  import { theme, cycleTheme } from '../../lib/theme.svelte';
  import SideShell from '../../shell/SideShell.svelte';
  import { hub } from './hub.svelte';
  import { parse, pathOf, type Page } from './route';
  import Overview from './overview/Overview.svelte';
  import HubBoard from './board/HubBoard.svelte';
  import CardPanel from './board/CardPanel.svelte';
  import People from './people/People.svelte';
  import Inbox from './inbox/Inbox.svelte';
  import Settings from './settings/Settings.svelte';

  /** The team hub (`loom hub serve`, under /hub): the laptop board's shell around the team's pages. People are
   *  assigned features and modules here; their agents' items stay on each laptop and roll up into the cards. */
  const PAGES: { id: Page; label: string; icon: IconName }[] = [
    { id: 'overview', label: 'Overview', icon: 'home' },
    { id: 'board', label: 'Board', icon: 'board' },
    { id: 'people', label: 'People', icon: 'team' },
    { id: 'insights', label: 'Insights', icon: 'insights' },
    { id: 'inbox', label: 'Inbox', icon: 'inbox' },
    { id: 'settings', label: 'Settings', icon: 'link' },
  ];
  /** `/hub/board/TEAM-12` is the board with that card open: the link a Jira story and a laptop item carry. */
  function follow(page?: Page) {
    const r = parse(location.pathname, location.hash);
    if (r.legacy) history.replaceState(null, '', pathOf(r));
    hub.follow(r, page);
  }
  follow();
  const page = $derived(hub.page);
  let menu = $state(false);

  // Insights is its own module (LOOM-638); the hub runs without it until it lands.
  const insightsModule: (() => Promise<{ default: Component }>) | undefined = Object.values(
    import.meta.glob<{ default: Component }>('./insights/HubInsights.svelte'),
  )[0];
  const hasInsights = insightsModule !== undefined;
  let Insights = $state<Component | null>(null);
  $effect(() => {
    if (page === 'insights' && !Insights && insightsModule) void insightsModule().then((m) => (Insights = m.default));
  });

  const unread = $derived(hub.audit.filter((r) => !r.taken_at && !r.expired_at && !r.withdrawn_at && r.to_person === hub.me?.id).length);
  const ownerWaits = $derived(hub.overview?.owner_decisions.filter((d) => !d.answered_at).length ?? 0);
  const open = $derived(hub.peek ? hub.card(hub.peek) : undefined);

  function go(e: MouseEvent, p: Page) {
    if (e.metaKey || e.ctrlKey || e.shiftKey) return;
    e.preventDefault();
    menu = false;
    hub.go(p);
  }
  const signIn = () => `/hub/login?next=${encodeURIComponent(location.pathname)}`;

  onMount(() => {
    document.body.classList.add('hub');
    const onHash = () => follow();
    const onPop = (e: PopStateEvent) => follow((e.state as { page?: Page } | null)?.page);
    window.addEventListener('hashchange', onHash);
    window.addEventListener('popstate', onPop);
    void hub.load();
    const t = setInterval(() => document.visibilityState === 'visible' && void hub.load(), 30_000);
    return () => {
      clearInterval(t);
      window.removeEventListener('hashchange', onHash);
      window.removeEventListener('popstate', onPop);
    };
  });
</script>

<div class="shell">
  <SideShell home="/hub/overview" tag="team hub" onhome={(e) => go(e, 'overview')} bind:menu menuBadge={ownerWaits}>
    <nav aria-label="Team pages">
      {#each PAGES as p (p.id)}
        <a href="/hub/{p.id}" class:on={page === p.id} aria-current={page === p.id ? 'page' : undefined} onclick={(e) => go(e, p.id)} title={p.label}>
          <Icon name={p.icon} size={15} /><span class="label">{p.label}</span>
          {#if p.id === 'overview' && ownerWaits}<span class="badge hot" aria-label="{ownerWaits} decisions waiting">{ownerWaits}</span>{/if}
          {#if p.id === 'inbox' && unread}<span class="badge" aria-label="{unread} unopened">{unread}</span>{/if}
        </a>
      {/each}
    </nav>
    {#snippet foot()}
      {#if hub.me}<span class="who" title={hub.me.id}><Icon name="me" size={14} /><span class="label">{hub.me.name ?? hub.me.id}</span></span>{/if}
      <button class="btn ghost small foot-btn" onclick={cycleTheme} title="Theme: {theme.mode}" aria-label="Theme: {theme.mode}">
        <Icon name={theme.mode === 'dark' ? 'moon' : 'sun'} size={14} /><span class="label">{theme.mode === 'system' ? 'System theme' : theme.mode === 'dark' ? 'Dark' : 'Light'}</span>
      </button>
    {/snippet}
  </SideShell>

  <div class="main-pane" data-hub-page={page}>
    {#if hub.signedOut}
      <div class="gate">
        <h1>Sign in to the team hub</h1>
        <p>Sign in to see the team's board, who has what, and what waits on whom.</p>
        <a class="btn primary" href={signIn()}>Sign in</a>
      </div>
    {:else}
      {#if hub.missing}
        <p class="missing" role="status"><Icon name="link" size={14} /><span>{hub.missing}</span><button class="btn ghost small" onclick={() => hub.close()}>Dismiss</button></p>
      {/if}
      {#if hub.error}<p class="error" role="alert">Couldn't load everything: {hub.error}. <button class="btn small" onclick={() => hub.load()}>Try again</button></p>{/if}
      {#if page === 'overview'}
        <Overview />
      {:else if page === 'board'}
        <HubBoard />
      {:else if page === 'people'}
        <People />
      {:else if page === 'insights'}
        {#if Insights}<Insights />{:else}<p class="soon">{hasInsights ? 'Loading insights…' : 'Insights arrive with the next hub update.'}</p>{/if}
      {:else if page === 'inbox'}
        <Inbox />
      {:else}
        <Settings />
      {/if}
    {/if}
  </div>
</div>

{#if open}{#key open.id}<CardPanel card={open} />{/key}{/if}

<div class="toasts" aria-live="polite">
  {#if hub.toast}
    {@const t = hub.toast}
    <div class="toast" role="status">
      <span>{t.text}</span>
      {#if t.undo}
        <button class="btn ghost small" onclick={async () => {
          const undo = t.undo;
          hub.toast = null;
          const err = await undo?.();
          if (err) hub.notify(`Couldn't undo: ${err}`);
        }}>Undo</button>
      {/if}
    </div>
  {/if}
</div>

<style>
  /* Keys such as TEAM-4 keep a plain hyphen (the font's contextual forms raise it between capitals). */
  :global(body.hub) {
    font-variant-ligatures: no-contextual;
  }
  .toasts {
    position: fixed;
    bottom: var(--s4);
    left: 50%;
    z-index: 40;
    transform: translateX(-50%);
  }
  .toast {
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-height: 40px;
    padding: 0 var(--s2) 0 var(--s3);
    border-radius: var(--radius);
    background: var(--surface-overlay);
    color: var(--text);
    font-size: var(--text-md);
    box-shadow: var(--shadow-overlay);
    animation: rise var(--medium) cubic-bezier(0.23, 1, 0.32, 1);
  }
  .toast .btn {
    min-height: 32px;
    color: var(--accent-ink);
    font-weight: 600;
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(6px);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .toast {
      animation: none;
    }
  }
  .shell {
    display: grid;
    grid-template-columns: 220px minmax(0, 1fr);
    height: 100dvh;
  }
  .main-pane {
    min-width: 0;
    min-height: 0;
    overflow: auto;
    background: var(--surface-app);
  }
  .who {
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 28px;
    padding: 0 var(--s2);
    color: var(--text-2);
    font-size: var(--text-sm);
    overflow: hidden;
  }
  .gate {
    max-width: 420px;
    margin: 18vh auto 0;
    padding: 0 var(--s4);
    text-align: center;
  }
  .gate h1 {
    margin: 0 0 var(--s2);
    font-size: 18px;
    font-weight: 600;
  }
  .gate p {
    margin: 0 0 var(--s4);
    color: var(--text-2);
  }
  .error {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: 0;
    padding: var(--s2) var(--s4);
    color: var(--red-ink);
    background: var(--red-soft);
    font-size: var(--text-sm);
  }
  .missing {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: 0;
    padding: var(--s1) var(--s4);
    border-bottom: 1px solid var(--line);
    color: var(--text-2);
    background: var(--surface-raised);
    font-size: var(--text-sm);
  }
  .missing span {
    flex: 1;
  }
  .soon {
    padding: var(--s8) var(--s4);
    color: var(--text-2);
    text-align: center;
  }
  @media (max-width: 1199px) and (min-width: 721px) {
    .shell {
      grid-template-columns: 48px minmax(0, 1fr);
    }
    .who {
      display: none;
    }
  }
  @media (max-width: 720px) {
    .shell {
      grid-template-columns: 1fr;
      grid-template-rows: auto minmax(0, 1fr);
    }
  }
</style>
