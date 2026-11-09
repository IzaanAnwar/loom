<script lang="ts">
  import { onMount } from 'svelte';
  import { live } from '../../lib/live.svelte';
  import { navigate, route } from '../../lib/router.svelte';
  import { withParams } from '../../lib/query';
  import { ui } from '../../lib/ui.svelte';
  import { GROUPINGS, views, type Grouping, type Layout } from '../../lib/views.svelte';
  import type { WorkCard } from '../../lib/types';
  import { repoName } from '../home/words';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import Zone from './Zone.svelte';
  import ListView from './ListView.svelte';
  import { COLUMNS, GROUP_WORD, QUICK, columnOf, laneOf, matcher, type ColumnKey, type Filters, type Quick } from './filters';
  import { STAGE_LABEL, STAGE_STATE } from '../../lib/stages';

  onMount(() => void live.start());

  const params = $derived(new URLSearchParams(route.search));
  const layout = $derived<Layout>(params.get('layout') === 'list' ? 'list' : 'board');
  const group = $derived<Grouping>((GROUPINGS as string[]).includes(params.get('group') ?? '') ? (params.get('group') as Grouping) : 'none');
  const filters = $derived<Filters>({
    q: params.get('q') ?? '',
    repo: params.get('repo') ?? '',
    person: params.get('person') ?? '',
    session: params.get('session') ?? '',
    label: params.get('label') ?? '',
    quick: params.get('quick') ?? '',
  });
  const viewId = $derived(params.get('view'));
  const view = $derived(views.saved.find((v) => v.id === viewId) ?? null);
  const filtered = $derived(Object.values(filters).some(Boolean) || group !== 'none');

  /** Every board setting lives in the URL, so a view is a link and back undoes a filter. */
  function set(patch: Record<string, string>) {
    const clean = Object.fromEntries(
      Object.entries(patch).map(([k, v]) => [k, (k === 'layout' && v === 'board') || (k === 'group' && v === 'none') ? '' : v]),
    );
    navigate(`/board${withParams(route.search, clean)}`, true);
  }
  function toggleLayout() {
    set({ layout: layout === 'board' ? 'list' : 'board' });
  }

  let query = $derived(filters.q);
  let typing: ReturnType<typeof setTimeout> | undefined;
  function search(v: string) {
    query = v;
    clearTimeout(typing);
    typing = setTimeout(() => set({ q: v }), 120);
  }

  const match = $derived(matcher({ ...filters, q: query }));
  const cards = $derived(live.cards().filter(match));

  const facets = $derived.by(() => {
    const all = live.cards();
    const uniq = (xs: (string | null | undefined)[]) => [...new Set(xs.filter((x): x is string => !!x))].sort();
    const sessions = Object.fromEntries(
      all.flatMap((c) => (c.owner ? [[c.owner.session_id, c.owner.session_name ?? `session ${c.owner.session_id.slice(0, 8)}`]] : [])),
    ) as Record<string, string>;
    return {
      repos: uniq(all.map((c) => c.repo)),
      people: uniq(all.map((c) => c.accountable_id)),
      sessions: Object.entries(sessions).sort((a, b) => a[1].localeCompare(b[1])),
      labels: uniq(all.flatMap((c) => c.areas)),
    };
  });

  const columns = COLUMNS;

  /** Swimlanes in key order, each with its cards per column, sorted by hand order then priority. */
  const lanes = $derived.by(() => {
    const keys = [...new Set(cards.map((c) => laneOf(c, group).key))].sort();
    if (!keys.length) keys.push('');
    return keys.map((key) => {
      const inLane = cards.filter((c) => laneOf(c, group).key === key);
      const cells = Object.fromEntries(
        COLUMNS.map((col) => [col.key, views.sorted(col.key, inLane.filter((c) => columnOf(c) === col.key))]),
      ) as Record<ColumnKey, WorkCard[]>;
      return { key, label: inLane[0] ? laneOf(inLane[0], group).label : '', cells };
    });
  });
  const total = (key: ColumnKey) => cards.filter((c) => columnOf(c) === key).length;
  let shutLanes = $state<Record<string, boolean>>({});

  const listGroups = $derived.by(() => {
    if (group === 'none') {
      return COLUMNS.map((col) => ({
        key: col.key,
        label: col.label,
        state: col.state,
        cards: views.sorted(col.key, cards.filter((c) => columnOf(c) === col.key)),
      })).filter((g) => g.cards.length);
    }
    return lanes
      .map((l) => ({ key: l.key, label: l.label, cards: COLUMNS.flatMap((col) => l.cells[col.key]) }))
      .filter((g) => g.cards.length);
  });


  let naming = $state<string | null>(null);
  async function saveView() {
    const name = naming?.trim();
    naming = null;
    if (!name) return;
    const f = Object.fromEntries(Object.entries({ ...filters, q: query }).filter(([, v]) => v));
    const id = view?.id ?? `v${Date.now().toString(36)}`;
    const next = { id, name, filters: f, group, layout };
    try {
      await views.save(view ? views.saved.map((v) => (v.id === id ? next : v)) : [...views.saved, next]);
      set({ view: id });
    } catch (e) {
      live.toast(`Could not save the view: ${(e as Error).message}`);
    }
  }
  async function deleteView() {
    if (!view) return;
    try {
      await views.save(views.saved.filter((v) => v.id !== view.id));
      navigate('/board', true);
    } catch (e) {
      live.toast(`Could not delete the view: ${(e as Error).message}`);
    }
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key !== 'b' || e.metaKey || e.ctrlKey || e.altKey || ui.modal) return;
    if ((e.target as HTMLElement).closest('input, textarea, select, [contenteditable]')) return;
    e.preventDefault();
    toggleLayout();
  }}
/>

<main class="page" data-page="board">
  <PageHeader title={view?.name ?? 'Board'} icon={layout === 'list' ? 'list' : 'board'} sub={view ? 'saved view' : undefined}>
    <label class="search">
      <Icon name="search" size={14} />
      <span class="sr-only">Filter items</span>
      <input
        id="board-filter"
        type="search"
        placeholder="Filter"
        value={query}
        oninput={(e) => search(e.currentTarget.value)}
        onkeydown={(e) => e.key === 'Escape' && e.currentTarget.blur()}
        bind:this={ui.search}
      />
      <kbd aria-hidden="true">/</kbd>
    </label>
    <div class="seg" role="group" aria-label="Layout">
      <button class:on={layout === 'board'} aria-pressed={layout === 'board'} onclick={() => set({ layout: 'board' })} title="Board  B"
        ><Icon name="board" size={14} /><span class="wide">Board</span></button
      >
      <button class:on={layout === 'list'} aria-pressed={layout === 'list'} onclick={() => set({ layout: 'list' })} title="List  B"
        ><Icon name="list" size={14} /><span class="wide">List</span></button
      >
    </div>
    <label class="select" title="Group into swimlanes">
      <Icon name="group" size={14} />
      <span class="sr-only">Group by</span>
      <select value={group} onchange={(e) => set({ group: e.currentTarget.value })} aria-label="Group by">
        {#each GROUPINGS as g (g)}<option value={g}>{GROUP_WORD[g]}</option>{/each}
      </select>
    </label>
    {#if naming !== null}
      <form class="name" onsubmit={(e) => (e.preventDefault(), void saveView())}>
        <!-- svelte-ignore a11y_autofocus -->
        <input
          class="input"
          aria-label="View name"
          placeholder="View name"
          bind:value={naming}
          autofocus
          onkeydown={(e) => e.key === 'Escape' && (naming = null)}
          onblur={() => !naming?.trim() && (naming = null)}
        />
        <button class="btn small primary" type="submit">Save</button>
      </form>
    {:else if view}
      <button class="btn small" onclick={() => (naming = view.name)}>Update view</button>
      <button class="btn ghost small icon" onclick={deleteView} aria-label="Delete view" title="Delete view"><Icon name="trash" size={14} /></button>
    {:else if filtered}
      <button class="btn small" onclick={() => (naming = '')}>Save view</button>
    {/if}
    <button class="btn primary small" onclick={() => (ui.create = { state: 'todo' })}>
      <Icon name="plus" size={13} /><span class="wide">New</span><kbd>C</kbd>
    </button>
  </PageHeader>

  <div class="filterbar" aria-label="Filters">
    {#each Object.entries(QUICK) as [k, q] (k)}
      <button class="pill" aria-pressed={filters.quick === k} onclick={() => set({ quick: filters.quick === k ? '' : (k as Quick) })}
        >{q.label}<span class="n">{live.cards().filter(q.test).length}</span></button
      >
    {/each}
    <span class="sep"></span>
    <select class="facet" class:set={filters.repo} value={filters.repo} onchange={(e) => set({ repo: e.currentTarget.value })} aria-label="Filter by repo">
      <option value="">Repo</option>
      {#each facets.repos as r (r)}<option value={r}>{repoName(r)}</option>{/each}
    </select>
    <select class="facet" class:set={filters.person} value={filters.person} onchange={(e) => set({ person: e.currentTarget.value })} aria-label="Filter by person">
      <option value="">Person</option>
      <option value="-">Unassigned</option>
      {#each facets.people as p (p)}<option value={p}>{p}</option>{/each}
    </select>
    <select class="facet" class:set={filters.session} value={filters.session} onchange={(e) => set({ session: e.currentTarget.value })} aria-label="Filter by session">
      <option value="">Session</option>
      {#each facets.sessions as [id, name] (id)}<option value={id}>{name}</option>{/each}
    </select>
    <select class="facet" class:set={filters.label} value={filters.label} onchange={(e) => set({ label: e.currentTarget.value })} aria-label="Filter by label">
      <option value="">Label</option>
      {#each facets.labels as l (l)}<option value={l}>{l}</option>{/each}
    </select>
    {#if Object.values(filters).some(Boolean)}
      <button class="btn ghost small" onclick={() => set({ q: '', repo: '', person: '', session: '', label: '', quick: '' })}>Clear</button>
    {/if}
    <span class="grow"></span>
    <span class="shown">{cards.length} of {live.cards().length}</span>
  </div>

  {#if !live.board}
    <div class="skeleton-board" aria-busy="true" aria-label="Loading the board">
      {#each [0, 1, 2, 3, 4] as i (i)}<div><span class="skeleton"></span><span class="skeleton"></span><span class="skeleton"></span></div>{/each}
    </div>
  {:else if layout === 'list'}
    <ListView groups={listGroups} />
  {:else}
    <div class="board" style:--cols={columns.length}>
      <div class="heads">
        {#each columns as col (col.key)}
          <div class="colhead">
            <StatusIcon state={STAGE_STATE[col.stages[col.stages.length - 1]]} label={col.label} />
            <span class="cl">{col.label}</span>
            <span class="count" title={col.stages.map((st) => `${STAGE_LABEL[st]} ${cards.filter((c) => c.stage === st).length}`).join(' · ')}
              >{total(col.key)}</span
            >
            <span class="grow"></span>
            {#if col.key === 'shipped'}
              <button class="btn ghost small" onclick={() => live.showAllDone(!live.doneSince)} title="Shipped work shows for 14 days unless you ask for older"
                >{live.doneSince ? '14 days' : 'Older'}</button
              >
            {/if}
            {#if col.key === 'planned'}
              <button class="btn ghost small icon" onclick={() => (ui.create = { state: 'todo' })} aria-label="New item in Planned" title="New item in Planned"
                ><Icon name="plus" size={14} /></button
              >
            {/if}
          </div>
        {/each}
      </div>
      {#each lanes as lane (lane.key)}
        {#if group !== 'none'}
          {@const n = Object.values(lane.cells).reduce((s, l) => s + l.length, 0)}
          <button class="lane" onclick={() => (shutLanes[lane.key] = !shutLanes[lane.key])} aria-expanded={!shutLanes[lane.key]}>
            <span class="chev" class:shut={shutLanes[lane.key]}><Icon name="down" size={12} /></span>
            <span>{lane.label}</span><span class="count">{n}</span>
          </button>
        {/if}
        {#if !shutLanes[lane.key]}
          <div class="cells">
            {#each columns as col (col.key)}
              <div class="cell" data-column={col.key}>
                <Zone column={col.key} stages={col.stages} into={col.state} cards={lane.cells[col.key]} empty={group === 'none' ? col.empty : undefined} />
              </div>
            {/each}
          </div>
        {/if}
      {/each}
    </div>
  {/if}
</main>

<style>
  .page {
    container-type: inline-size;
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }
  .search {
    position: relative;
    display: flex;
    align-items: center;
    gap: 6px;
    height: var(--control);
    padding: 0 6px 0 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text-3);
    transition: border-color var(--fast) var(--ease);
  }
  .search:focus-within {
    border-color: var(--accent);
  }
  .search input {
    width: 160px;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
  }
  .seg {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-sunken);
  }
  .seg button {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 22px;
    padding: 0 8px;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-sm);
    font-weight: 500;
    cursor: pointer;
    transition:
      background var(--fast) var(--ease),
      color var(--fast) var(--ease);
  }
  .seg button.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--line);
  }
  .seg button:focus-visible {
    outline: 2px solid var(--accent);
  }
  .select {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: var(--control);
    padding: 0 4px 0 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    color: var(--text-2);
  }
  .select select {
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: var(--text-sm);
    outline: none;
  }
  .filterbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding: var(--s2) var(--s4);
    border-bottom: 1px solid var(--line);
  }
  .pill {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 24px;
    padding: 0 8px;
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius-pill);
    color: var(--text-2);
    font-size: var(--text-sm);
    cursor: pointer;
    transition:
      background var(--fast) var(--ease),
      border-color var(--fast) var(--ease);
  }
  .pill:hover {
    background: var(--surface-hover);
  }
  .pill[aria-pressed='true'] {
    border-style: solid;
    border-color: transparent;
    background: var(--accent-soft);
    color: var(--accent-ink);
  }
  .pill:focus-visible {
    outline: 2px solid var(--accent);
  }
  .pill .n {
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .sep {
    width: 1px;
    height: 16px;
    margin: 0 4px;
    background: var(--line);
  }
  .facet {
    height: 24px;
    padding: 0 4px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text-2);
    font-size: var(--text-sm);
    max-width: 150px;
  }
  .facet.set {
    border-color: var(--accent);
    color: var(--accent-ink);
  }
  .grow {
    flex: 1;
  }
  .name {
    display: flex;
    gap: 4px;
  }
  .name .input {
    width: 160px;
    min-height: 24px;
    height: 24px;
  }
  .shown {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }

  .board {
    --colw: clamp(220px, calc((100cqw - 24px - 4 * 12px) / 5), 340px);
    flex: 1;
    overflow: auto;
    padding: 0 var(--s3) var(--s6);
  }
  .heads,
  .cells {
    display: grid;
    grid-template-columns: repeat(var(--cols), var(--colw));
    gap: var(--s3);
    width: max-content;
  }
  .heads {
    position: sticky;
    top: 0;
    z-index: 2;
    padding-top: var(--s3);
    background: var(--surface-app);
  }
  .colhead {
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 32px;
    padding: 0 4px 0 6px;
    font-weight: 500;
  }
  .cl {
    white-space: nowrap;
  }
  .lane {
    all: unset;
    position: sticky;
    left: 0;
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 32px;
    margin-top: var(--s3);
    padding: 0 6px;
    font-weight: 500;
    cursor: pointer;
  }
  .lane:focus-visible {
    outline: 2px solid var(--accent);
  }
  .chev {
    display: inline-flex;
    color: var(--text-3);
    transition: transform var(--fast) var(--ease);
  }
  .chev.shut {
    transform: rotate(-90deg);
  }
  .cell {
    position: relative;
    display: flex;
    flex-direction: column;
    min-height: 48px;
    padding: 4px;
    border-radius: var(--radius);
    background: var(--surface-sunken);
  }
  .skeleton-board {
    display: flex;
    gap: var(--s3);
    padding: var(--s4);
  }
  .skeleton-board div {
    display: grid;
    gap: 6px;
    flex: 0 0 280px;
  }
  .skeleton-board span {
    height: 84px;
  }

  @media (max-width: 900px) {
    .wide {
      display: none;
    }
    .search input {
      width: 100px;
    }
  }
  @media (max-width: 640px) {
    .board {
      --colw: 84vw;
      scroll-snap-type: x mandatory;
    }
    .cell {
      scroll-snap-align: start;
    }
  }
</style>
