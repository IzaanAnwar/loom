<script lang="ts">
  import { onMount, tick } from 'svelte';
  import HomePage from './routes/home/HomePage.svelte';
  import BoardPage from './routes/board/BoardPage.svelte';
  import MyWork from './routes/my/MyWork.svelte';
  import TeamPage from './routes/team/TeamPage.svelte';
  import FeedPage from './routes/feed/FeedPage.svelte';
  import ProgressPage from './routes/progress/ProgressPage.svelte';
  import Insights from './routes/insights/Insights.svelte';
  import NowPage from './routes/now/NowPage.svelte';
  import RulesPage from './routes/rules/RulesPage.svelte';
  import { PAGES, CHORDS } from './lib/nav';
  import AgentsPage from './routes/agents/AgentsPage.svelte';
  import WorkPage from './routes/work/WorkPage.svelte';
  import RunPage from './routes/runs/RunPage.svelte';
  import DecisionPage from './routes/decisions/DecisionPage.svelte';
  import ReleasesPage from './routes/releases/ReleasesPage.svelte';
  import TrainPage from './routes/train/TrainPage.svelte';
  import PlannedPage from './routes/planned/PlannedPage.svelte';
  import OverviewPage from './routes/overview/OverviewPage.svelte';
  import RoadmapPage from './routes/roadmap/RoadmapPage.svelte';
  import SessionPage from './routes/sessions/SessionPage.svelte';
  import RoomPage from './routes/room/RoomPage.svelte';
  import MistakesPage from './routes/mistakes/MistakesPage.svelte';
  import LearningPage from './routes/learning/LearningPage.svelte';
  import CoordPage from './routes/coord/CoordPage.svelte';
  import ReviewPage from './routes/review/ReviewPage.svelte';
  import SettingsPage from './routes/settings/SettingsPage.svelte';
  import DocsPage from './routes/docs/DocsPage.svelte';
  import DocView from './routes/docs/DocView.svelte';
  import NotFound from './routes/notfound/NotFound.svelte';
  import KitPage from './routes/kit/KitPage.svelte';
  import DigestPage from './routes/digest/DigestPage.svelte';
  import Palette, { type Command } from './routes/board/Palette.svelte';
  import PreviewDrawer from './routes/search/PreviewDrawer.svelte';
  import SearchPage from './routes/search/SearchPage.svelte';
  import WorkDrawer from './routes/board/WorkDrawer.svelte';
  import Sidebar from './shell/Sidebar.svelte';
  import Peek from './shell/Peek.svelte';
  import Help from './shell/Help.svelte';
  import PropertyMenu from './shell/PropertyMenu.svelte';
  import AcceptDialog from './routes/board/AcceptDialog.svelte';
  import { api } from './lib/api';
  import { live } from './lib/live.svelte';
  import { back, decisionPath, navigate, param, route, workPath } from './lib/router.svelte';
  import { cycleTheme } from './lib/theme.svelte';
  import { ui, type PropertyKind } from './lib/ui.svelte';
  import { views } from './lib/views.svelte';
  import { loadRepoPrefixes } from './lib/repos.svelte';
  import { HORIZONS, WORK_STATES } from './lib/types';

  onMount(() => {
    // Old links `/?item=ITEM-n` and `/?item=D-n` go to their canonical pages.
    const item = new URLSearchParams(route.search).get('item')?.trim();
    if (route.path === '/' && item) navigate(/^D-\d+$/.test(item) ? decisionPath(item) : workPath(item), true);
    if (route.path.startsWith('/kpi')) navigate('/insights', true);
    void live.start();
    void views.load();
    loadRepoPrefixes();
  });

  // LOOM-490: a local count of which pages are opened (no third party, no person), read by `loom kpi v3`.
  $effect(() => {
    void api.pageView(route.path).catch(() => {});
  });

  const page = $derived.by(() => {
    const p = route.path;
    if (param('work')) return 'work';
    if (param('runs')) return 'run';
    if (param('decisions')) return 'decision';
    if (param('sessions')) return 'session';
    for (const [prefix, name] of [
      ['/board', 'board'],
      ['/planned', 'planned'],
      ['/overview', 'overview'],
      ['/roadmap', 'roadmap'],
      ['/my', 'my'],
      ['/team', 'team'],
      ['/feed', 'feed'],
      ['/progress', 'progress'],
      ['/room', 'room'],
      ['/mistakes', 'mistakes'],
      ['/learning', 'learning'],
      ['/coord', 'coord'],
      ['/review', 'review'],
      ['/settings', 'settings'],
      ['/insights', 'insights'],
      ['/kpi', 'insights'],
      ['/releases', 'releases'],
      ['/train', 'train'],
      ['/needs', 'now'],
      ['/now', 'now'],
      ['/rules', 'rules'],
      ['/agents', 'agents'],
      ['/search', 'search'],
      ['/docs', 'docs'],
      ['/kit', 'kit'],
      ['/digest', 'digest'],
    ] as const) {
      if (p.startsWith(prefix)) return name;
    }
    return p === '/' || p === '' ? 'home' : 'notfound';
  });
  const docParam = $derived(page === 'docs' ? new URLSearchParams(route.search).get('path') : null);
  /** Where Esc leads from a page opened directly: the list it belongs to. */
  const parent = $derived(page === 'work' ? '/board' : page === 'run' ? '/agents' : page === 'decision' ? '/now' : page === 'session' ? '/team' : null);

  const GO = CHORDS;
  let leader = 0;

  /** The cards the keyboard walks: the page's, never the peek panel's. */
  function cards(): HTMLElement[] {
    return [...document.querySelectorAll<HTMLElement>('.main-pane [data-card]')];
  }
  function focusCard(el: HTMLElement | undefined) {
    if (!el) return;
    el.focus();
    el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    if (ui.peek) ui.openPeek(el.dataset.card!);
  }
  function current(): HTMLElement | undefined {
    const active = document.activeElement?.closest<HTMLElement>('.main-pane [data-card]');
    if (active) return active;
    const id = ui.peek ?? ui.focused;
    return id ? cards().find((c) => c.dataset.card === id) : undefined;
  }
  /** j/k walk a board column (or the list); the arrows jump to the nearest card in the next column. */
  function step(dx: number, dy: number) {
    const all = cards();
    const at = current();
    if (!at) return focusCard(all[0]);
    const col = at.closest<HTMLElement>('[data-column]')?.dataset.column;
    if (dy) {
      const lane = col ? all.filter((c) => c.closest<HTMLElement>('[data-column]')?.dataset.column === col) : all;
      return focusCard(lane[Math.max(0, Math.min(lane.length - 1, lane.indexOf(at) + dy))]);
    }
    if (!col) return;
    const cols = [...new Set(all.map((c) => c.closest<HTMLElement>('[data-column]')?.dataset.column))];
    const y = at.getBoundingClientRect().top;
    for (let i = cols.indexOf(col) + dx; i >= 0 && i < cols.length; i += dx) {
      const next = all.filter((c) => c.closest<HTMLElement>('[data-column]')?.dataset.column === cols[i]);
      if (next.length) {
        const near = next.reduce((a, b) => (Math.abs(b.getBoundingClientRect().top - y) < Math.abs(a.getBoundingClientRect().top - y) ? b : a));
        return focusCard(near);
      }
    }
  }
  /** The item the property keys act on: the focused card, else the open panel, else the item page. */
  const target = () => current()?.dataset.card ?? ui.peek ?? param('work');

  function keydown(e: KeyboardEvent) {
    if (e.key.toLowerCase() === 'k' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      if (!ui.menu && !ui.create && !ui.help) ui.palette = !ui.palette;
      return;
    }
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || ui.modal || ui.help) return;
    const el = e.target as HTMLElement;
    if (el.closest('input, textarea, select, [contenteditable]')) {
      if (e.key === 'Escape') el.blur();
      return;
    }
    // Enter and Space activate the focused button or link; a shortcut never takes them away from it.
    if ((e.key === 'Enter' || e.key === ' ') && el.closest('a, button, summary, [role="button"]')) return;
    if (Date.now() - leader < 900 && GO[e.key]) {
      e.preventDefault();
      leader = 0;
      navigate(GO[e.key]);
      return;
    }
    const id = target();
    const prop: Record<string, PropertyKind> = { s: 'status', p: 'priority', a: 'assignee', l: 'label' };
    const keys: Record<string, () => void> = {
      g: () => (leader = Date.now()),
      c: () => (ui.create = /^\/(planned|roadmap)/.test(route.path) ? { state: 'backlog', horizon: 'next' } : { state: 'todo' }),
      '/': () => (ui.search ? ui.search.focus() : (ui.palette = true)),
      '?': () => (ui.help = true),
      j: () => step(0, 1),
      ArrowDown: () => step(0, 1),
      k: () => step(0, -1),
      ArrowUp: () => step(0, -1),
      ArrowLeft: () => step(-1, 0),
      ArrowRight: () => step(1, 0),
      Enter: () => {
        const at = current();
        if (at) ui.openPeek(at.dataset.card!);
      },
      Escape: () => {
        if (ui.peek) {
          const id = ui.peek;
          ui.closePeek();
          void tick().then(() => cards().find((c) => c.dataset.card === id)?.focus());
        } else if (parent) back(parent);
      },
      H: () => moveBy(-1),
      L: () => moveBy(1),
    };
    if (id && prop[e.key]) keys[e.key] = () => (ui.menu = { kind: prop[e.key], id });
    const fn = keys[e.key];
    if (!fn) return;
    e.preventDefault();
    fn();
  }

  function moveBy(stepBy: -1 | 1) {
    const id = current()?.dataset.card ?? ui.peek;
    const card = id ? live.cards().find((c) => c.id === id) : undefined;
    if (card) live.moveBy(card, stepBy);
  }

  const commands = $derived.by((): Command[] => {
    const out: Command[] = [];
    for (const d of live.home?.needs_me.decisions ?? live.board?.needs_you ?? []) {
      out.push({ id: `d-${d.id}`, group: 'Needs you', label: `${d.id} ${d.what}`, hint: d.gate_for ? `gate: ${d.gate_for}` : d.kind, run: () => navigate(decisionPath(d.id)) });
      for (const o of d.options) {
        out.push({
          id: `d-${d.id}-${o}`,
          group: 'Needs you',
          label: `Answer ${d.id}: ${o}`,
          hint: d.what,
          run: () => void live.resolveDecision(d.id, () => api.answer(d.id, o), d.work_id),
        });
      }
    }
    out.push({ id: 'new', group: 'Actions', label: 'Create an item', hint: 'C', run: () => (ui.create = { state: 'todo' }) });
    const id = target();
    if (id) {
      for (const [k, kind] of [['S', 'status'], ['P', 'priority'], ['A', 'assignee'], ['L', 'label']] as const) {
        out.push({ id: `prop-${kind}`, group: 'Actions', label: `${id}: set ${kind}`, hint: k, run: () => (ui.menu = { kind, id }) });
      }
      for (const s of WORK_STATES) out.push({ id: `move-${s}`, group: 'Actions', label: `${id}: move to ${s.replace('_', ' ')}`, run: () => void live.move(id, s) });
      for (const h of HORIZONS) out.push({ id: `plan-${h}`, group: 'Actions', label: `${id}: plan for ${h}`, hint: h === 'now' ? 'on the board' : 'Planned', run: () => void live.act(() => api.plan(id, h), id) });
    }
    for (const p of [...PAGES, { href: '/board?layout=list', label: 'List', chord: undefined }]) {
      out.push({ id: `go-${p.href}`, group: 'Go to', label: p.label, hint: p.chord ? `G ${p.chord.toUpperCase()}` : '', run: () => navigate(p.href) });
    }
    for (const v of views.saved) {
      out.push({
        id: `view-${v.id}`,
        group: 'Views',
        label: v.name,
        hint: v.layout,
        run: () => navigate(`/board?${new URLSearchParams({ view: v.id, layout: v.layout, group: v.group, ...v.filters })}`),
      });
    }
    out.push({ id: 'done', group: 'Actions', label: live.doneSince ? 'Done: last 14 days only' : 'Done: show older', run: () => live.showAllDone(!live.doneSince) });
    out.push({ id: 'theme', group: 'Actions', label: 'Switch theme', hint: 'system, light, dark', run: cycleTheme });
    out.push({ id: 'help', group: 'Actions', label: 'Keyboard shortcuts', hint: '?', run: () => (ui.help = true) });
    for (const c of live.cards()) {
      out.push({ id: `w-${c.id}`, group: 'Work', label: `${c.id} ${c.title}`, hint: c.state.replace('_', ' '), run: () => ui.openPeek(c.id) });
    }
    return out;
  });
</script>

<svelte:window
  onkeydown={keydown}
  onclickcapture={(e) => {
    // Rendered markdown can still carry a GitHub link; on demo data none of them is the owner's.
    const a = (e.target as HTMLElement).closest?.('a[href]') as HTMLAnchorElement | null;
    // A rendered link to a document opens in the reader in place, wherever it sits.
    if (a && a.origin === location.origin && a.pathname === '/docs' && a.search !== location.search && !(e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0)) {
      e.preventDefault();
      navigate(a.pathname + a.search + a.hash);
      return;
    }
    if (live.home?.demo && a && /^https?:\/\/([^/]*\.)?github\.com\//i.test(a.href)) {
      e.preventDefault();
      live.toast('Demo data: links to GitHub are off', 'info');
    }
  }}
/>

<div class="shell">
  <Sidebar />
  <div class="main-pane" style:--banner-h={live.home?.demo ? '32px' : '0px'}>
    {#if live.home?.demo}
      <p class="demo-banner" role="status" data-demo>Demo data, not your real board. Numbers are made up and links to GitHub are off.</p>
    {/if}
    {#if live.updated}
      <p class="updated" role="status" data-updated>
        A newer loom is installed. <button class="btn small" onclick={() => location.reload()}>Reload</button>
      </p>
    {/if}
    {#if live.signedOut}
      <p class="signed-out" role="alert">Signed out of the board. Run <code>loom ui</code> to log in again.</p>
    {/if}
    {#if page === 'work'}
      {#key param('work')}<WorkPage id={param('work')!} />{/key}
    {:else if page === 'run'}
      {#key param('runs')}<RunPage id={param('runs')!} />{/key}
    {:else if page === 'decision'}
      {#key param('decisions')}<DecisionPage id={param('decisions')!} />{/key}
    {:else if page === 'session'}
      {#key param('sessions')}<SessionPage id={param('sessions')!} />{/key}
    {:else if page === 'board'}
      <BoardPage />
    {:else if page === 'planned'}
      <PlannedPage />
    {:else if page === 'overview'}
      <OverviewPage />
    {:else if page === 'roadmap'}
      <RoadmapPage />
    {:else if page === 'my'}
      <MyWork />
    {:else if page === 'team'}
      <TeamPage />
    {:else if page === 'feed'}
      <FeedPage />
    {:else if page === 'progress'}
      <ProgressPage />
    {:else if page === 'room'}
      <RoomPage />
    {:else if page === 'mistakes'}
      <MistakesPage />
    {:else if page === 'learning'}
      <LearningPage />
    {:else if page === 'coord'}
      <CoordPage />
    {:else if page === 'review'}
      <ReviewPage />
    {:else if page === 'settings'}
      <SettingsPage />
    {:else if page === 'kit'}
      <KitPage />
    {:else if page === 'digest'}
      <DigestPage />
    {:else if page === 'notfound'}
      <NotFound />
    {:else if page === 'insights'}
      <Insights />
    {:else if page === 'releases'}
      <ReleasesPage />
    {:else if page === 'train'}
      <TrainPage />
    {:else if page === 'now'}
      <NowPage />
    {:else if page === 'rules'}
      <RulesPage />
    {:else if page === 'agents'}
      <AgentsPage />
    {:else if page === 'search'}
      <SearchPage />
    {:else if page === 'docs'}
      {#key route.search}
        {#if docParam}<DocView path={docParam} />{:else}<DocsPage />{/if}
      {/key}
    {:else}
      <HomePage />
    {/if}
  </div>
</div>

{#if ui.peek && page !== 'work'}<Peek id={ui.peek} />{/if}
{#if ui.palette}<Palette {commands} onclose={() => (ui.palette = false)} />{/if}
{#if ui.preview}{#key ui.preview.id}<PreviewDrawer id={ui.preview.id} terms={ui.preview.terms} />{/key}{/if}
{#if ui.menu}{#key ui.menu}<PropertyMenu />{/key}{/if}
<AcceptDialog />
{#if ui.help}<Help />{/if}
{#if ui.create}
  <WorkDrawer editId={null} startIn={ui.create?.state ?? "todo"} onclose={() => (ui.create = null)} />
{/if}

<div class="toasts" aria-live="assertive">
  {#each live.toasts as t (t.id)}
    <div class="toast {t.tone}" role={t.tone === 'error' ? 'alert' : 'status'}>{t.text}</div>
  {/each}
</div>

<style>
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
  .signed-out {
    margin: 0;
    padding: var(--s2) var(--s4);
    color: var(--amber-ink);
    background: var(--amber-soft);
    font-size: var(--text-sm);
  }
  .updated {
    position: sticky;
    top: 0;
    z-index: 6;
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: 0;
    padding: var(--s1) var(--s4);
    color: var(--text);
    background: var(--accent-soft);
    font-size: var(--text-sm);
  }
  .demo-banner {
    position: sticky;
    top: 0;
    z-index: 5;
    height: var(--banner-h);
    margin: 0;
    padding: 0 var(--s4);
    overflow: hidden;
    color: var(--amber-ink);
    background: var(--amber-soft);
    font-size: var(--text-sm);
    font-weight: 500;
    line-height: var(--banner-h);
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .toasts {
    position: fixed;
    bottom: var(--s4);
    left: 50%;
    transform: translateX(-50%);
    display: grid;
    gap: var(--s2);
    z-index: 40;
    width: min(480px, calc(100vw - 32px));
  }
  .toast {
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    background: var(--surface-raised);
    color: var(--text);
    font-size: var(--text-md);
    box-shadow: var(--shadow-float);
    animation: rise var(--medium) var(--ease);
  }
  .toast.error {
    box-shadow:
      inset 3px 0 0 var(--red),
      var(--shadow-float);
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(6px);
    }
  }
  @media (max-width: 1199px) and (min-width: 721px) {
    .shell {
      grid-template-columns: 48px minmax(0, 1fr);
    }
  }
  @media (max-width: 720px) {
    .shell {
      grid-template-columns: 1fr;
      grid-template-rows: auto minmax(0, 1fr);
    }
  }
</style>
