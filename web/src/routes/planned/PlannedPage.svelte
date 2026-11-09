<script lang="ts">
  import { onMount } from 'svelte';
  import { flip } from 'svelte/animate';
  import { dragHandleZone, type DndEvent } from 'svelte-dnd-action';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago, safeUrl } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { navigate, route } from '../../lib/router.svelte';
  import { withParams } from '../../lib/query';
  import { throttle } from '../../lib/throttle';
  import { ui } from '../../lib/ui.svelte';
  import type { GhIssue, Horizon, Planned, WorkCard } from '../../lib/types';
  import { PRIORITIES } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import { repoName } from '../home/words';
  import PlanRow from './PlanRow.svelte';
  import { rankWrites } from './rank';

  /** The horizon past now: what comes next, what comes later, and the GitHub issues nobody planned yet. The
   *  board holds only now; this page is where the rest waits. */
  onMount(() => {
    void live.start();
    void load();
  });

  let planned = $state<Planned | null>(null);
  let error = $state<string | null>(null);
  async function load() {
    try {
      planned = await api.planned();
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  const later = throttle(() => void load(), 600);
  $effect(() => {
    const e = live.lastEvent;
    if (e && (e.type.startsWith('work.') || e.type.startsWith('issue.') || e.type.startsWith('run.started') || e.type.startsWith('sync.'))) later();
  });

  const params = $derived(new URLSearchParams(route.search));
  const group = $derived<'none' | 'repo' | 'area'>((['repo', 'area'] as const).find((g) => g === params.get('group')) ?? 'none');
  const sort = $derived<'rank' | 'priority'>(params.get('sort') === 'priority' ? 'priority' : 'rank');
  const manual = $derived(group === 'none' && sort === 'rank');
  function set(patch: Record<string, string>) {
    navigate(`/planned${withParams(route.search, patch)}`, true);
  }

  const byPriority = (a: WorkCard, b: WorkCard) =>
    PRIORITIES.indexOf(a.priority) - PRIORITIES.indexOf(b.priority) || a.created_at.localeCompare(b.created_at);
  const sorted = (cards: WorkCard[]) => (sort === 'priority' ? [...cards].sort(byPriority) : cards);
  function groups(cards: WorkCard[]): { key: string; label: string; cards: WorkCard[] }[] {
    if (group === 'none') return [{ key: '', label: '', cards: sorted(cards) }];
    const keyOf = (c: WorkCard) => (group === 'repo' ? (c.repo ?? '') : (c.areas[0] ?? ''));
    const keys = [...new Set(cards.map(keyOf))].sort((a, b) => (a === '' ? 1 : b === '' ? -1 : a.localeCompare(b)));
    return keys.map((k) => ({
      key: k,
      label: k === '' ? (group === 'repo' ? 'No repo' : 'No area') : group === 'repo' ? repoName(k) : k,
      cards: sorted(cards.filter((c) => keyOf(c) === k)),
    }));
  }

  const reduced = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
  const flipMs = reduced ? 0 : 150;
  let drag = $state<{ next: WorkCard[]; later: WorkCard[]; now: WorkCard[] } | null>(null);
  const lists = $derived(drag ?? { next: planned?.next ?? [], later: planned?.later ?? [], now: [] });

  function consider(h: Horizon, e: CustomEvent<DndEvent<WorkCard>>) {
    live.dragStarted();
    drag = { ...(drag ?? { next: planned?.next ?? [], later: planned?.later ?? [], now: [] }), [h]: e.detail.items };
  }

  async function finalize(h: Horizon, e: CustomEvent<DndEvent<WorkCard>>) {
    const items = e.detail.items;
    const moved = items.find((c) => c.id === e.detail.info.id);
    live.dragEnded();
    if (!moved) {
      if (h !== 'now') return;
      drag = null;
      return;
    }
    drag = null;
    if (h === 'now') return void plan(moved.id, 'now');
    const writes = rankWrites(items, moved.id);
    if (planned) {
      const rank = new Map(writes);
      const placed = items.map((c) => ({ ...c, horizon: h, plan_rank: rank.get(c.id) ?? c.plan_rank }));
      const other = h === 'next' ? 'later' : 'next';
      planned = { ...planned, [h]: placed, [other]: planned[other].filter((c) => c.id !== moved.id) };
    }
    for (const [id, rank] of writes) {
      try {
        await api.plan(id, h, rank);
      } catch (err) {
        live.toast(`Could not plan ${id}: ${(err as Error).message}`);
        break;
      }
    }
    await load();
    void live.refresh();
  }

  async function plan(id: string, to: Horizon) {
    const ok = await live.act(() => api.plan(id, to), id);
    if (ok && to === 'now') live.toast(`${id} is on the board`, 'info');
    await load();
  }

  async function planIssue(i: GhIssue) {
    let created = '';
    const ok = await live.act(async () => {
      created = (await api.planIssue(i.ref)).work.id;
    });
    if (ok) live.toast(`${created} planned for next from ${repoName(i.repo)}#${i.number}`, 'info');
    await load();
  }

  const staleSet = $derived(new Set(planned?.stale_issues ?? []));
  async function parkStale() {
    let n = 0;
    const ok = await live.act(async () => {
      n = (await api.parkIssues()).parked.length;
    });
    if (ok) live.toast(`Parked ${n} stale ${n === 1 ? 'issue' : 'issues'}; one that changes on GitHub comes back`, 'info');
    await load();
  }

  function keydown(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey || ui.modal) return;
    const el = e.target as HTMLElement;
    if (el.closest('input, textarea, select, [contenteditable]')) return;
    const card = el.closest<HTMLElement>('[data-card]')?.dataset.card;
    if (e.key === 'n' && card) {
      e.preventDefault();
      void plan(card, 'now');
      return;
    }
    const issue = el.closest<HTMLElement>('[data-issue]')?.dataset.issue;
    const found = issue ? planned?.issues.find((i) => i.ref === issue) : undefined;
    if (e.key === 'p' && found) {
      e.preventDefault();
      void planIssue(found);
    }
  }

  const sections = $derived([
    { key: 'next' as const, label: 'Next', hint: 'Up after what is on the board now', cards: lists.next },
    { key: 'later' as const, label: 'Later', hint: 'Wanted, not soon', cards: lists.later },
  ]);
  let shut = $state<Record<string, boolean>>({});
</script>

<svelte:window onkeydown={keydown} />

<main class="page" data-page="planned">
  <PageHeader title="Planned" icon="clock" sub={planned ? `${planned.next.length} next · ${planned.later.length} later · ${planned.issues.length} untriaged` : undefined}>
    <label class="select" title="Group">
      <Icon name="group" size={14} />
      <span class="sr-only">Group by</span>
      <select value={group} onchange={(e) => set({ group: e.currentTarget.value === 'none' ? '' : e.currentTarget.value })} aria-label="Group by">
        <option value="none">No grouping</option>
        <option value="repo">Repo</option>
        <option value="area">Area</option>
      </select>
    </label>
    <div class="seg" role="group" aria-label="Order">
      <button class:on={sort === 'rank'} aria-pressed={sort === 'rank'} onclick={() => set({ sort: '' })} title="Your order: drag to change it">Your order</button>
      <button class:on={sort === 'priority'} aria-pressed={sort === 'priority'} onclick={() => set({ sort: 'priority' })}>Priority</button>
    </div>
    <button class="btn primary small" onclick={() => (ui.create = { state: 'backlog', horizon: 'next' })}>
      <Icon name="plus" size={13} /><span class="wide">New</span><kbd>C</kbd>
    </button>
  </PageHeader>

  {#if error}
    <p class="err" role="alert">Could not read the plan: {error}</p>
  {:else if !planned}
    <div class="body" aria-busy="true"><span class="skeleton"></span><span class="skeleton"></span><span class="skeleton"></span></div>
  {:else}
    <div class="body">
      {#if manual}
        <div
          class="to-board"
          use:dragHandleZone={{ items: lists.now, flipDurationMs: flipMs, type: 'plan', dropTargetStyle: {}, dropTargetClasses: ['drop'] }}
          onconsider={(e) => consider('now', e)}
          onfinalize={(e) => finalize('now', e)}
          aria-label="Drop here to put an item on the board"
        >
          {#each lists.now as c (c.id)}<div class="ghost-row">{c.id} {c.title}</div>{/each}
          {#if !lists.now.length}<span><Icon name="board" size={13} />Drop an item here, or press <kbd>N</kbd> on it, to put it on the board</span>{/if}
        </div>
      {/if}

      {#each sections as sec (sec.key)}
        <section class="group" aria-label={sec.label} data-column={sec.key}>
          <button class="ghead" onclick={() => (shut[sec.key] = !shut[sec.key])} aria-expanded={!shut[sec.key]}>
            <span class="chev" class:shut={shut[sec.key]}><Icon name="down" size={12} /></span>
            <span class="gl">{sec.label}</span><span class="count">{sec.cards.length}</span>
            <span class="hint">{sec.hint}</span>
          </button>
          {#if !shut[sec.key]}
            {#if manual}
              <div
                class="list"
                role="list"
                use:dragHandleZone={{ items: sec.cards, flipDurationMs: flipMs, type: 'plan', dropTargetStyle: {}, dropTargetClasses: ['drop'] }}
                onconsider={(e) => consider(sec.key, e)}
                onfinalize={(e) => finalize(sec.key, e)}
              >
                {#each sec.cards as c (c.id)}
                  <div animate:flip={{ duration: flipMs }}><PlanRow card={c} draggable fit={planned?.fits?.[c.id]} onplan={plan} /></div>
                {/each}
              </div>
              {#if !sec.cards.length}<p class="empty">Nothing here. Drag an item in, or plan one from the board.</p>{/if}
            {:else}
              {#each groups(sec.cards) as g (g.key)}
                {#if g.label}<h3 class="sub">{g.label}<span class="count">{g.cards.length}</span></h3>{/if}
                <div class="list" role="list">
                  {#each g.cards as c (c.id)}<PlanRow card={c} fit={planned?.fits?.[c.id]} onplan={plan} />{/each}
                </div>
              {/each}
              {#if !sec.cards.length}<p class="empty">Nothing here.</p>{/if}
            {/if}
          {/if}
        </section>
      {/each}

      {#if planned.now_off_board.length}
        <section class="group" aria-label="On now, off the board" data-column="off-board">
          <button class="ghead" onclick={() => (shut.off = !shut.off)} aria-expanded={!shut.off}>
            <span class="chev" class:shut={shut.off}><Icon name="down" size={12} /></span>
            <span class="gl">On now, off the board</span><span class="count">{planned.now_off_board.length}</span>
            <span class="hint">Backlog on now that nobody triaged or touched in 14 days: set a priority (<kbd>P</kbd>) or plan it</span>
          </button>
          {#if !shut.off}
            <div class="list" role="list">
              {#each sorted(planned.now_off_board) as c (c.id)}<PlanRow card={c} onplan={plan} />{/each}
            </div>
          {/if}
        </section>
      {/if}

      <section class="group" aria-label="Untriaged GitHub issues">
        <button class="ghead" onclick={() => (shut.issues = !shut.issues)} aria-expanded={!shut.issues}>
          <span class="chev" class:shut={shut.issues}><Icon name="down" size={12} /></span>
          <span class="gl">Untriaged GitHub issues</span><span class="count">{planned.issues.length}</span>
          <span class="hint">Open in the synced repos, no item yet{planned.issues_synced_at ? ` · synced ${ago(planned.issues_synced_at, clock.now)} ago` : ''}</span>
        </button>
        {#if staleSet.size}
          <div class="stale-bar">
            <span>{staleSet.size} untouched on GitHub for 60 days</span>
            <button class="btn small" onclick={parkStale} data-park title="Hide them here until they change on GitHub">Park {staleSet.size} stale</button>
          </div>
        {/if}
        {#if !shut.issues}
          <div class="list" role="list">
            {#each planned.issues as i (i.ref)}
              <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
              <div class="issue" data-issue={i.ref} tabindex="0" role="listitem" aria-label="{repoName(i.repo)}#{i.number} {i.title}">
                <Icon name="issue" size={14} />
                <span class="iref">{repoName(i.repo)}#{i.number}</span>
                <a class="ititle" href={safeUrl(i.url)} target="_blank" rel="noopener noreferrer" tabindex="-1">{i.title}</a>
                {#each i.labels.slice(0, 2) as l (l)}<span class="chip">{l}</span>{/each}
                {#if staleSet.has(i.ref)}<span class="chip warning">stale</span>{/if}
                {#if i.author}<span class="who">{i.author}</span>{/if}
                <span class="when">{ago(i.updated_at, clock.now)}</span>
                <button class="btn small" onclick={() => planIssue(i)} title="Make an item for it, linked to the issue  P">Plan it<kbd>P</kbd></button>
              </div>
            {:else}
              <p class="empty">Every open issue has an item.</p>
            {/each}
          </div>
        {/if}
      </section>
    </div>
  {/if}
</main>

<style>
  .page {
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }
  .body {
    display: grid;
    align-content: start;
    gap: var(--s4);
    padding: var(--s4) var(--s6) var(--s8);
    max-width: 1100px;
  }
  .err {
    margin: var(--s4) var(--s6);
    color: var(--red-ink);
  }
  .select {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: var(--control);
    padding: 0 6px 0 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text-3);
  }
  .select select {
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
    font: inherit;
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
    height: calc(var(--control) - 6px);
    padding: 0 8px;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-sm);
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
  .to-board {
    display: grid;
    place-items: center;
    min-height: 44px;
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius);
    color: var(--text-3);
    font-size: var(--text-sm);
    transition: background var(--fast) var(--ease);
  }
  .to-board span {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .to-board:global(.drop),
  .list:global(.drop) {
    background: var(--accent-soft);
  }
  .ghost-row {
    color: var(--text-2);
  }
  .group {
    display: grid;
    gap: 0;
  }
  .ghead {
    all: unset;
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 32px;
    cursor: pointer;
    border-radius: var(--radius);
  }
  .ghead:focus-visible {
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
  .gl {
    font-weight: 600;
  }
  .hint {
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: var(--s2) 0 4px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-3);
  }
  .list {
    display: grid;
    min-height: 8px;
    border: 1px solid var(--line);
    border-bottom: 0;
    border-radius: var(--radius);
    overflow: hidden;
    transition: background var(--fast) var(--ease);
  }
  .list:empty {
    border: 0;
  }
  .issue {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 38px;
    padding: 0 var(--s2) 0 var(--s3);
    border-bottom: 1px solid var(--line);
    background: var(--surface);
    color: var(--text-3);
    min-width: 0;
  }
  .issue:hover {
    background: var(--surface-hover);
  }
  .issue:focus-visible {
    outline: none;
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .iref {
    flex: none;
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .ititle {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text);
  }
  .who,
  .when {
    flex: none;
    font-size: var(--text-xs);
  }
  .empty {
    margin: 4px 0 0;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .skeleton {
    display: block;
    height: 38px;
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .hint,
    .who,
    .when,
    .issue .chip,
    .select,
    .seg,
    .wide {
      display: none;
    }
  }
  @media (hover: none) {
    .to-board {
      display: none;
    }
  }
  .stale-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
    margin: 0 0 var(--s2);
    color: var(--text-2);
    font-size: var(--text-sm);
  }
</style>
