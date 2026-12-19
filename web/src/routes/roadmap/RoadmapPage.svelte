<script lang="ts">
  import { onMount } from 'svelte';
  import { flip } from 'svelte/animate';
  import { dragHandleZone, type DndEvent } from 'svelte-dnd-action';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { action, actorName, ago, describe } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { link, workPath } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import { ui } from '../../lib/ui.svelte';
  import type { Epic, EpicRow as ProgressLine, Event, Horizon, Roadmap, WorkCard } from '../../lib/types';
  import ProgressRow from '../shared/ProgressRow.svelte';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import EventIcon from '../shared/EventIcon.svelte';
  import { rankWrites } from '../planned/rank';
  import EpicRow from './EpicRow.svelte';

  /** Epics on now, next and later with their children and progress, the plans agents proposed, and what agents
   *  changed in the plan since the owner last looked. */
  let rows = $state<ProgressLine[]>([]);
  let rowsError = $state<string | null>(null);
  onMount(() => {
    void live.start();
    void load();
  });
  $effect(() => {
    void live.home?.seq;
    api.epicRows().then(
      (r) => {
        rows = r;
        rowsError = null;
      },
      (e) => (rowsError = (e as Error).message),
    );
  });

  let map = $state<Roadmap | null>(null);
  let error = $state<string | null>(null);
  async function load() {
    try {
      map = await api.roadmap();
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  const later = throttle(() => void load(), 600);
  $effect(() => {
    const e = live.lastEvent;
    if (e && (e.type.startsWith('work.') || e.type.startsWith('decision.') || e.type.startsWith('pr.') || e.type.startsWith('run.started'))) later();
  });

  const reduced = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
  const flipMs = reduced ? 0 : 150;
  const HORIZONS: { key: Horizon; label: string; hint: string }[] = [
    { key: 'now', label: 'Now', hint: 'On the board' },
    { key: 'next', label: 'Next', hint: 'Up after now' },
    { key: 'later', label: 'Later', hint: 'Wanted, not soon' },
  ];
  const byId = $derived(new Map((map?.epics ?? []).map((e) => [e.card.id, e])));
  let drag = $state<Partial<Record<Horizon, WorkCard[]>> | null>(null);
  /** A shipped epic leaves its horizon for Shipped: done work is not "now". */
  /** Finished is every part shipped (LOOM-503), never the rolled-up stage: an epic with follow-ups left stays open. */
  const isShipped = (e: Epic) => {
    const p = e.progress.parts;
    return p?.total ? p.live + p.tested === p.total : e.card.stage === 'qa_verified' || e.card.stage === 'in_prod';
  };
  const cards = (h: Horizon) =>
    drag?.[h] ?? (map?.epics ?? []).filter((e) => e.card.horizon === h && !isShipped(e)).map((e) => e.card);
  const shippedEpics = $derived((map?.epics ?? []).filter(isShipped));
  const epicOf = (c: WorkCard): Epic | undefined => byId.get(c.id);

  function consider(h: Horizon, e: CustomEvent<DndEvent<WorkCard>>) {
    live.dragStarted();
    drag = { ...Object.fromEntries(HORIZONS.map((x) => [x.key, cards(x.key)])), [h]: e.detail.items };
  }

  async function finalize(h: Horizon, e: CustomEvent<DndEvent<WorkCard>>) {
    const items = e.detail.items;
    const moved = items.find((c) => c.id === e.detail.info.id);
    live.dragEnded();
    if (!moved) return;
    // The dropped order stays on screen until the server's comes back.
    drag = { ...drag, [h]: items };
    for (const [id, rank] of rankWrites(items, moved.id)) {
      try {
        await api.plan(id, h, rank);
      } catch (err) {
        live.toast(`Could not plan ${id}: ${(err as Error).message}`);
        break;
      }
    }
    await load();
    drag = null;
  }

  async function plan(id: string, to: Horizon) {
    const ok = await live.act(() => api.plan(id, to), id);
    if (ok && to === 'now') live.toast(`${id} is on the board`, 'info');
    await load();
  }

  async function markSeen() {
    if (!map) return;
    const seq = map.seq;
    const ok = await live.act(() => api.seenPlan(seq));
    if (ok) await load();
  }

  function keydown(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey || ui.modal) return;
    const el = e.target as HTMLElement;
    if (el.closest('input, textarea, select, [contenteditable]')) return;
    const card = el.closest<HTMLElement>('[data-card]')?.dataset.card;
    if (e.key === 'n' && card) {
      e.preventDefault();
      void plan(card, 'now');
    }
  }

  /** The item a change is about, by id, from the epics and their children. */
  const titles = $derived(new Map((map?.epics ?? []).flatMap((e) => [e.card, ...e.children]).map((c) => [c.id, c.title])));
  /** What changed and who did it, once. */
  function changeText(e: Event): string {
    const a = action(e);
    return a.byActor ? describe(e, live.runKinds) : `${a.text}, by ${actorName(e, live.runKinds)}`;
  }
  let shut = $state<Record<string, boolean>>({});
  let shippedOpen = $state(false);
</script>

<svelte:window onkeydown={keydown} />

<main class="page" data-page="roadmap">
  <PageHeader
    title="Roadmap"
    icon="group"
    sub={map ? `${map.epics.length} ${map.epics.length === 1 ? 'epic' : 'epics'}${map.changes.length ? ` · ${map.changes.length} plan ${map.changes.length === 1 ? 'change' : 'changes'} since you looked` : ''}` : undefined}
  >
    <button class="btn primary small" onclick={() => (ui.create = { state: 'backlog', horizon: 'next' })}>
      <Icon name="plus" size={13} /><span class="wide">New</span><kbd>C</kbd>
    </button>
  </PageHeader>
  {#if rows.length}
    <section class="progress" aria-labelledby="progress-h">
      <h2 id="progress-h" class="sr-only">Progress per epic</h2>
      {#each rows as row (row.work.id)}<ProgressRow {row} />{/each}
    </section>
  {:else if rowsError}
    <p class="quiet-err" role="status">Progress per epic is unavailable: {rowsError}</p>
  {/if}

  {#if error}
    <p class="err" role="alert">Could not read the roadmap: {error}</p>
  {:else if !map}
    <div class="body" aria-busy="true"><span class="skeleton"></span><span class="skeleton"></span></div>
  {:else}
    <div class="body">
      {#if map.changes.length}
        <section class="changes" aria-label="Plan changes since you looked">
          <header>
            <h2>{map.changes.length} plan {map.changes.length === 1 ? 'change' : 'changes'} since you looked</h2>
            <span class="hint">by agents and teammates; yours aren't listed</span>
            <span class="grow"></span>
            <button class="btn small" onclick={markSeen}><Icon name="check" size={13} />Mark seen</button>
          </header>
          <ol>
            {#each map.changes as e (e.seq)}
              <li>
                <EventIcon type={e.type} />
                {#if e.work_id}<a class="mono" href={workPath(e.work_id)} onclick={link}>{e.work_id}</a>{/if}
                <span class="what">{changeText(e)}{#if e.work_id && titles.get(e.work_id)}<span class="muted"> · {titles.get(e.work_id)}</span>{/if}</span>
                <time class="muted" datetime={e.ts} title={e.ts}>{ago(e.ts, clock.now)}</time>
              </li>
            {/each}
          </ol>
        </section>
      {/if}

      {#each HORIZONS as h (h.key)}
        {@const list = cards(h.key)}
        <section class="group" aria-label={h.label} data-column={h.key}>
          <button class="ghead" onclick={() => (shut[h.key] = !shut[h.key])} aria-expanded={!shut[h.key]}>
            <span class="chev" class:shut={shut[h.key]}><Icon name="down" size={12} /></span>
            <span class="gl">{h.label}</span><span class="count">{list.length}</span>
            <span class="hint">{h.hint}</span>
          </button>
          {#if !shut[h.key]}
            <div
              class="list"
              role="list"
              use:dragHandleZone={{ items: list, flipDurationMs: flipMs, type: 'epic', dropTargetStyle: {}, dropTargetClasses: ['drop'] }}
              onconsider={(e) => consider(h.key, e)}
              onfinalize={(e) => finalize(h.key, e)}
            >
              {#each list as c (c.id)}
                {@const epic = epicOf(c)}
                <div animate:flip={{ duration: flipMs }}>
                  {#if epic}<EpicRow {epic} draggable onplan={plan} onchanged={load} />{:else}<div class="ghost-row">{c.id} {c.title}</div>{/if}
                </div>
              {/each}
            </div>
            {#if !list.length}<p class="empty">No epics {h.key === 'now' ? 'on the board' : `planned for ${h.key}`}.</p>{/if}
          {/if}
        </section>
      {/each}

      {#if shippedEpics.length}
        <section class="group" aria-label="Shipped" data-column="shipped">
          <button class="ghead" onclick={() => (shippedOpen = !shippedOpen)} aria-expanded={shippedOpen}>
            <span class="chev" class:shut={!shippedOpen}><Icon name="down" size={12} /></span>
            <span class="gl">Shipped</span><span class="count">{shippedEpics.length}</span>
            <span class="hint">QA verified or in prod, the last 14 days</span>
          </button>
          {#if shippedOpen}
            <div class="list" role="list">
              {#each shippedEpics as epic (epic.card.id)}<div role="listitem"><EpicRow {epic} onplan={plan} onchanged={load} /></div>{/each}
            </div>
          {/if}
        </section>
      {/if}

      {#if !map.epics.length}
        <p class="intro">
          An epic is a top-level item with sub-items. Agents propose a plan with <code>loom work decompose ITEM-n --plan plan.toml --propose</code>; it shows here for you to approve.
        </p>
      {/if}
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
  .changes {
    display: grid;
    gap: var(--s2);
    padding: var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .changes header {
    display: flex;
    align-items: center;
    gap: var(--s2);
    flex-wrap: wrap;
  }
  .changes h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .changes ol {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
    max-height: 280px;
    overflow-y: auto;
  }
  .changes li {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 28px;
    font-size: var(--text-sm);
    min-width: 0;
  }
  .changes a {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .what {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .muted {
    color: var(--text-3);
  }
  time {
    flex: none;
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .grow {
    flex: 1;
  }
  .group {
    display: grid;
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
  .list:global(.drop) {
    background: var(--accent-soft);
  }
  .ghost-row {
    color: var(--text-2);
  }
  .empty,
  .intro {
    margin: 4px 0 0;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .skeleton {
    display: block;
    height: 44px;
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .hint,
    .wide {
      display: none;
    }
  }
  .progress {
    display: grid;
    max-width: calc(1100px - 2 * var(--s6));
    margin: var(--s2) var(--s6) 0;
    border-bottom: 1px solid var(--line);
  }
  @media (max-width: 720px) {
    .progress {
      margin: var(--s2) var(--s4) 0;
    }
  }
  .progress > :global(.prow + .prow) {
    border-top: 1px solid var(--line);
  }
  .quiet-err {
    margin: var(--s2) var(--s6) 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
</style>
