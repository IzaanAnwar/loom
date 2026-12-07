<script lang="ts">
  import { COLUMNS, type Card, type Column, type Priority } from '../../../lib/hub-types';
  import PageHeader from '../../../shell/PageHeader.svelte';
  import Icon from '../../../lib/icons/Icon.svelte';
  import Avatar from '../../../lib/icons/Avatar.svelte';
  import PriorityIcon from '../../../lib/icons/PriorityIcon.svelte';
  import RepoIcon from '../../../lib/icons/RepoIcon.svelte';
  import LaneGrid from '../../board/LaneGrid.svelte';
  import ListGroups from '../../board/ListGroups.svelte';
  import { COLUMN_LABEL, age, day, hub, secsSince } from '../hub.svelte';
  import ColumnIcon from './ColumnIcon.svelte';
  import HubCard from './HubCard.svelte';
  import NewFeature from './NewFeature.svelte';

  /** The team board: commitments in six columns the facts decide (never dragged), as cards or rows. */
  type Layout = 'board' | 'list';
  type Group = 'none' | 'person' | 'feature';
  interface View {
    layout: Layout;
    group: Group;
    person: string;
    repo: string;
    feature: string;
    priority: string;
    label: string;
    /** 'cancelled' shows only cancelled cards; else they are off the columns. */
    ended: string;
    q: string;
  }
  const KEY = 'loom.hub.board';
  const BLANK: View = { layout: 'board', group: 'none', person: '', repo: '', feature: '', priority: '', label: '', ended: '', q: '' };
  function saved(): View {
    try {
      return { ...BLANK, ...(JSON.parse(localStorage.getItem(KEY) ?? '{}') as Partial<View>) };
    } catch {
      return { ...BLANK };
    }
  }
  const view = $state<View>(saved());
  $effect(() => {
    const v = JSON.stringify(view);
    try {
      localStorage.setItem(KEY, v);
    } catch {
      /* private window: the view just isn't remembered */
    }
  });

  let creating = $state(false);

  const EMPTY: Record<Column, string> = {
    shaping: 'Nothing being shaped',
    building: 'Nothing being built',
    waiting: 'Nothing waiting',
    on_qa: 'Nothing on QA',
    verified: 'Nothing waiting for a release',
    shipped: 'Nothing shipped in 14 days',
  };
  const PRIORITIES: Priority[] = ['urgent', 'high', 'medium', 'low', 'none'];
  const PRIORITY_WORD: Record<Priority, string> = { urgent: 'Urgent', high: 'High', medium: 'Medium', low: 'Low', none: 'No priority' };

  const all = $derived(hub.board?.cards ?? []);
  const features = $derived(all.filter((c) => !c.parent));
  const featureOf = (c: Card) => c.parent ?? c.id;
  const filtered = $derived.by(() => {
    const q = view.q.trim().toLowerCase();
    return all.filter(
      (c) =>
        (!view.person || (view.person === '-' ? !c.assignee : c.assignee === view.person)) &&
        (!view.repo || c.repo === view.repo) &&
        (!view.feature || featureOf(c) === view.feature) &&
        (!view.priority || c.priority === view.priority) &&
        (!view.label || c.labels.includes(view.label)) &&
        (view.ended === 'cancelled' ? c.ended === 'cancelled' : c.ended !== 'cancelled') &&
        (!q || [c.id, c.title, c.jira_key ?? '', c.repo ?? '', hub.name(c.assignee), ...c.labels].some((s) => s.toLowerCase().includes(q))),
    );
  });
  const rank = (c: Card) => (c.at_risk ? 0 : 1) * 10 + PRIORITIES.indexOf(c.priority);
  const sorted = (cs: Card[]) => [...cs].sort((a, b) => rank(a) - rank(b) || a.column_since.localeCompare(b.column_since));

  function laneOf(c: Card): { key: string; label: string } {
    if (view.group === 'person') return { key: c.assignee ?? '~', label: hub.name(c.assignee) };
    if (view.group === 'feature') {
      const f = featureOf(c);
      return { key: f, label: `${f} ${hub.card(f)?.title ?? ''}` };
    }
    return { key: '', label: '' };
  }
  const lanes = $derived.by(() => {
    const keys = [...new Map(filtered.map((c) => [laneOf(c).key, laneOf(c).label])).entries()].sort((a, b) => a[1].localeCompare(b[1]));
    if (!keys.length) keys.push(['', '']);
    return keys.map(([key, label]) => {
      const inLane = filtered.filter((c) => laneOf(c).key === key);
      const cells = Object.fromEntries(COLUMNS.map((col) => [col, sorted(inLane.filter((c) => c.column === col))])) as Record<Column, Card[]>;
      return { key, label, cells };
    });
  });
  const groups = $derived(
    view.group === 'none'
      ? COLUMNS.map((col) => ({ key: col, label: COLUMN_LABEL[col], items: sorted(filtered.filter((c) => c.column === col)) })).filter((g) => g.items.length)
      : lanes.map((l) => ({ key: l.key, label: l.label, items: COLUMNS.flatMap((col) => l.cells[col]) })).filter((g) => g.items.length),
  );
  const columns = COLUMNS.map((key) => ({ key }));
  const total = (col: Column) => filtered.filter((c) => c.column === col).length;
  const filtering = $derived(!!(view.person || view.repo || view.feature || view.priority || view.label || view.ended || view.q));
  const clear = () => Object.assign(view, { person: '', repo: '', feature: '', priority: '', label: '', ended: '', q: '' });
  type Facet = 'person' | 'repo' | 'feature' | 'priority' | 'label' | 'ended';
  /** A set filter's words: "Ana", "email", "TEAM-4 Renewals reminders". */
  const facetText = (f: Facet): string => {
    const v = view[f];
    if (f === 'person') return v === '-' ? 'Unassigned' : hub.name(v);
    if (f === 'feature') return `${v} ${hub.card(v)?.title ?? ''}`.trim();
    if (f === 'priority') return PRIORITY_WORD[v as Priority] ?? v;
    if (f === 'ended') return 'Cancelled';
    return v;
  };
  const FACET_LABEL: Record<Facet, string> = { person: 'Person', repo: 'Repo', feature: 'Feature', priority: 'Priority', label: 'Label', ended: 'Show' };
  const set = $derived((Object.keys(FACET_LABEL) as Facet[]).filter((f) => view[f]));
  /** An empty column under filters says which cards it has none of. */
  function noneIn(col: Column): string {
    const where = COLUMN_LABEL[col];
    if (set.length !== 1 || view.q.trim()) return `No matching cards in ${where}`;
    const f = set[0];
    const t = facetText(f);
    if (f === 'person') return view.person === '-' ? `No unassigned cards in ${where}` : `No cards for ${t} in ${where}`;
    if (f === 'feature') return `No cards from ${view.feature} in ${where}`;
    if (f === 'priority') return `No ${t.toLowerCase()} priority cards in ${where}`;
    if (f === 'ended') return `No cancelled cards in ${where}`;
    return `No ${t} cards in ${where}`;
  }
</script>

<main class="page" data-hub-board>
  <PageHeader title="Board" icon="board" sub={hub.board ? `Updated ${age(secsSince(hub.board.at))} ago` : undefined}>
    <label class="search">
      <Icon name="search" size={14} />
      <input type="search" placeholder="Filter" aria-label="Filter cards" bind:value={view.q} />
    </label>
    <div class="seg" role="group" aria-label="Layout">
      <button class:on={view.layout === 'board'} aria-pressed={view.layout === 'board'} onclick={() => (view.layout = 'board')}
        ><Icon name="board" size={14} /><span class="wide">Board</span></button
      >
      <button class:on={view.layout === 'list'} aria-pressed={view.layout === 'list'} onclick={() => (view.layout = 'list')}
        ><Icon name="list" size={14} /><span class="wide">List</span></button
      >
    </div>
    <label class="select" title="Group into swimlanes">
      <Icon name="group" size={14} />
      <select bind:value={view.group} aria-label="Swimlanes">
        <option value="none">Group: none</option>
        <option value="person">Group: person</option>
        <option value="feature">Group: feature</option>
      </select>
    </label>
    <button class="btn primary small" onclick={() => (creating = true)}><Icon name="plus" size={13} />New feature</button>
  </PageHeader>

  <div class="filterbar" aria-label="Filters">
    {#snippet chip(f: Facet)}
      <span class="fchip"
        ><span class="k">{FACET_LABEL[f]}:</span> {facetText(f)}<button onclick={() => (view[f] = '')} aria-label="Remove the filter {FACET_LABEL[f]}: {facetText(f)}"
          ><Icon name="close" size={11} /></button
        ></span
      >
    {/snippet}
    {#if view.person}{@render chip('person')}{:else}
      <select class="facet" bind:value={view.person} aria-label="Filter by person">
        <option value="">Person</option>
        <option value="-">Unassigned</option>
        {#each hub.board?.people ?? [] as p (p.id)}<option value={p.id}>{p.name ?? p.id}</option>{/each}
      </select>
    {/if}
    {#if view.repo}{@render chip('repo')}{:else}
      <select class="facet" bind:value={view.repo} aria-label="Filter by repo">
        <option value="">Repo</option>
        {#each hub.board?.repos ?? [] as r (r)}<option value={r}>{r}</option>{/each}
      </select>
    {/if}
    {#if view.feature}{@render chip('feature')}{:else}
      <select class="facet" bind:value={view.feature} aria-label="Filter by feature">
        <option value="">Feature</option>
        {#each features as f (f.id)}<option value={f.id}>{f.id} {f.title}</option>{/each}
      </select>
    {/if}
    {#if view.priority}{@render chip('priority')}{:else}
      <select class="facet" bind:value={view.priority} aria-label="Filter by priority">
        <option value="">Priority</option>
        {#each PRIORITIES as p (p)}<option value={p}>{PRIORITY_WORD[p]}</option>{/each}
      </select>
    {/if}
    {#if view.label}{@render chip('label')}{:else}
      <select class="facet" bind:value={view.label} aria-label="Filter by label">
        <option value="">Label</option>
        {#each hub.board?.labels ?? [] as l (l)}<option value={l}>{l}</option>{/each}
      </select>
    {/if}
    {#if view.ended}{@render chip('ended')}{:else}
      <select class="facet" bind:value={view.ended} aria-label="Show cancelled cards">
        <option value="">Show</option>
        <option value="cancelled">Cancelled</option>
      </select>
    {/if}
    {#if filtering}<button class="btn ghost small clear" onclick={clear}><Icon name="close" size={12} />Clear filters</button>{/if}
    <span class="grow"></span>
    <span class="shown" title="Cards move on their own as each person's laptop reports progress">{filtered.length} of {all.length} cards</span>
  </div>

  {#if !hub.board}
    <div class="skeleton-board" aria-busy="true" aria-label="Loading the board">
      {#each [0, 1, 2, 3, 4, 5] as i (i)}<div><span class="skeleton"></span><span class="skeleton"></span></div>{/each}
    </div>
  {:else if !all.length}
    <div class="first">
      <h2>No features on the board yet</h2>
      <p>Assign a feature to a person. Their laptop picks it up as an item, and the card moves here as the work does.</p>
      <button class="btn primary" onclick={() => (creating = true)}><Icon name="plus" size={14} />Assign a feature</button>
    </div>
  {:else if view.layout === 'list'}
    <ListGroups {groups} id={(c) => c.id} title={(c) => c.title} active={(c) => hub.peek === c.id} onopen={(c) => hub.open(c.id)} rowAttrs={(c) => ({ 'data-column': c.column })}>
      {#snippet icon(key: string)}
        {#if view.group === 'none'}<ColumnIcon column={key as Column} />{/if}
      {/snippet}
      {#snippet row(c: Card)}
        <span class="pri"><PriorityIcon priority={c.priority} /></span>
        <span class="id">{c.id}</span>
        <ColumnIcon column={c.column} />
        <button class="title" tabindex="-1" onclick={() => hub.open(c.id)}>{c.title}</button>
        <span class="facts">
          {#if c.parent}<span class="chip">Module of {c.parent}</span>{/if}
          {#if c.modules.length}<span class="chip">{c.modules.length} modules</span>{/if}
          {#if c.at_risk}<span class="chip critical"><Icon name="flag" size={11} />At risk</span>{/if}
          {#if c.blocked_by.length}<span class="chip critical" title="Waits until {c.blocked_by.join(', ')} ships"><Icon name="block" size={11} />Blocked</span>{/if}
          {#each c.labels.slice(0, 2) as l (l)}<span class="chip wide">{l}</span>{/each}
          {#if c.waiting.length}<span class="chip waiting" title={c.waiting.map((w) => w.what).join('\n')}><Icon name="clock" size={11} />{c.waiting.length} waiting</span>{/if}
          {#if c.rollup.total}<span class="parts wide">{c.rollup.qa_verified + c.rollup.in_prod}/{c.rollup.total} parts</span>{/if}
        </span>
        {#if c.target_date}<span class="date wide">{day(c.target_date)}</span>{/if}
        {#if c.repo}<span class="wide"><RepoIcon repo={c.repo} size={16} /></span>{/if}
        {#if c.assignee}<Avatar who={c.assignee} label="Assignee: {hub.name(c.assignee)}" size={18} />{:else}<span class="nobody">Unassigned</span>{/if}
      {/snippet}
      {#snippet empty()}No cards match. <button class="btn ghost small clear" onclick={clear}><Icon name="close" size={12} />Clear filters</button>{/snippet}
    </ListGroups>
  {:else}
    <LaneGrid {columns} {lanes} grouped={view.group !== 'none'}>
      {#snippet head(key: string)}
        <ColumnIcon column={key as Column} />
        <span class="cl">{COLUMN_LABEL[key as Column]}</span>
        <span class="count">{total(key as Column)}</span>
      {/snippet}
      {#snippet cell(key: string, cards: Card[])}
        <div class="stack">
          {#each cards as card (card.id)}<HubCard {card} />{/each}
        </div>
        {#if !cards.length && view.group === 'none'}
          {#if filtering}
            <p class="empty">{noneIn(key as Column)}<br /><button class="btn ghost small clear" onclick={clear}><Icon name="close" size={12} />Clear filters</button></p>
          {:else}
            <p class="empty">{EMPTY[key as Column]}</p>
          {/if}
        {/if}
      {/snippet}
    </LaneGrid>
  {/if}
</main>

{#if creating}<NewFeature onclose={() => (creating = false)} />{/if}

<style>
  .page {
    --colmin: 176px;
    container-type: inline-size;
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }
  .search {
    display: flex;
    align-items: center;
    gap: 6px;
    height: var(--control);
    padding: 0 6px 0 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text-3);
  }
  .search:focus-within {
    border-color: var(--accent);
  }
  .search input {
    width: 140px;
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
  .facet {
    height: 24px;
    padding: 0 4px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text-2);
    font-size: var(--text-sm);
    max-width: 180px;
  }
  /* A set filter: its field and value, removable. */
  .fchip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 24px;
    max-width: 240px;
    padding: 0 0 0 8px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--surface-active);
    color: var(--text);
    font-size: var(--text-sm);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .fchip .k {
    color: var(--text-2);
  }
  .fchip button {
    all: unset;
    display: inline-grid;
    place-items: center;
    width: 24px;
    height: 24px;
    color: var(--text-2);
    cursor: pointer;
  }
  .fchip button:hover {
    color: var(--text);
    background: var(--surface-hover);
  }
  .fchip button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .grow {
    flex: 1;
  }
  .shown {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .stack {
    display: grid;
    gap: 6px;
  }
  .empty {
    margin: 0;
    padding: var(--s3) var(--s2);
    color: var(--text-3);
    font-size: var(--text-sm);
    text-align: center;
  }
  /* A ghost button that still reads as one: its icon, its own line, a hairline on hover. */
  .clear {
    color: var(--text-2);
  }
  .clear:hover {
    border-color: var(--line-strong);
  }
  .empty .clear {
    margin-top: var(--s2);
  }
  .first {
    max-width: 440px;
    margin: 12vh auto 0;
    padding: 0 var(--s4);
    text-align: center;
  }
  .first h2 {
    margin: 0 0 var(--s2);
    font-size: var(--text-lg, 16px);
    font-weight: 600;
  }
  .first p {
    margin: 0 0 var(--s4);
    color: var(--text-2);
  }
  .skeleton-board {
    display: flex;
    gap: var(--s3);
    padding: var(--s4);
  }
  .skeleton-board div {
    display: grid;
    gap: 6px;
    flex: 0 0 220px;
  }
  .skeleton-board span {
    height: 84px;
  }
  .pri {
    display: inline-flex;
    width: 16px;
  }
  .id {
    flex: none;
    width: 56px;
    color: var(--text-3);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
  }
  .title {
    all: unset;
    flex: 1 1 auto;
    min-width: 80px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: 500;
    cursor: pointer;
  }
  .title::after {
    content: '';
    position: absolute;
    inset: 0;
  }
  .facts {
    position: relative;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 4px;
    flex: 0 1 auto;
    min-width: 0;
    max-width: 60%;
    overflow: hidden;
  }
  .parts,
  .date {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .date {
    width: 44px;
    text-align: right;
  }
  .nobody {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  @media (max-width: 900px) {
    .wide {
      display: none;
    }
    .search input {
      width: 90px;
    }
  }
</style>
