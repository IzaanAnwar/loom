<script lang="ts">
  import { dragHandle } from 'svelte-dnd-action';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { decisionPath, link } from '../../lib/router.svelte';
  import type { Epic, Horizon } from '../../lib/types';
  import { ui } from '../../lib/ui.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import PriorityIcon from '../../lib/icons/PriorityIcon.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import PlanRow from '../planned/PlanRow.svelte';
  import EpicProgress from './EpicProgress.svelte';

  /** One epic: its row with progress, its children as plan rows, and a proposed plan as ghost rows the owner
   *  approves or sends back. Promoting is the owner's: agents propose, the board puts work on now. */
  let {
    epic,
    draggable = false,
    onplan,
    onchanged,
  }: { epic: Epic; draggable?: boolean; onplan: (id: string, to: Horizon) => void; onchanged: () => void } = $props();

  /** Unset until toggled: a proposed plan opens the epic, so the owner sees what waits on them. */
  let toggled = $state<boolean | null>(null);
  const open = $derived(toggled ?? !!epic.proposal);
  let changing = $state(false);
  let note = $state('');
  let busy = $state(false);

  const c = $derived(epic.card);
  const waiting = $derived(epic.children.filter((k) => k.horizon !== 'now' && k.state !== 'done'));
  const promotable = $derived(c.horizon !== 'now' || waiting.length > 0);

  async function promote() {
    busy = true;
    const ids = [...(c.horizon === 'now' ? [] : [c.id]), ...waiting.map((k) => k.id)];
    const ok = await live.act(async () => {
      for (const id of ids) await api.plan(id, 'now');
    }, c.id);
    busy = false;
    if (ok) live.toast(`${c.id}${waiting.length ? ` and ${waiting.length} ${waiting.length === 1 ? 'child' : 'children'}` : ''} on the board`, 'info');
    onchanged();
  }

  async function approve() {
    const p = epic.proposal;
    if (!p) return;
    busy = true;
    const ok = await live.resolveDecision(p.decision_id, () => api.approvePlan(c.id, p.decision_id), c.id);
    busy = false;
    if (ok) live.toast(`${p.items.length} items created under ${c.id}`, 'info');
    onchanged();
  }

  async function sendBack(e: SubmitEvent) {
    e.preventDefault();
    const p = epic.proposal;
    const text = note.trim();
    if (!p || !text) return;
    busy = true;
    const ok = await live.resolveDecision(p.decision_id, () => api.answer(p.decision_id, `Change it: ${text}`), c.id);
    busy = false;
    if (ok) {
      note = '';
      changing = false;
    }
    onchanged();
  }
</script>

<div class="epic" data-epic={c.id}>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="row" data-card={c.id} tabindex="0" role="listitem" aria-label="{c.id} {c.title}" onfocus={() => (ui.focused = c.id)}>
    {#if draggable}
      <span class="handle" use:dragHandle aria-label="Drag {c.id} to reorder or to another horizon" title="Drag to reorder"
        ><svg viewBox="0 0 8 14" width="6" height="12" aria-hidden="true"
          ><circle cx="2" cy="2" r="1" /><circle cx="6" cy="2" r="1" /><circle cx="2" cy="7" r="1" /><circle cx="6" cy="7" r="1" /><circle
            cx="2"
            cy="12"
            r="1"
          /><circle cx="6" cy="12" r="1" /></svg
        ></span
      >
    {/if}
    <button class="chev" class:shut={!open} onclick={() => (toggled = !open)} aria-expanded={open} aria-label="{open ? 'Hide' : 'Show'} the children of {c.id}" tabindex="-1"
      ><Icon name="down" size={12} /></button
    >
    <span class="pri"><PriorityIcon priority={c.priority} /></span>
    <span class="id">{c.id}</span>
    <StatusIcon state={c.state} />
    <button class="title" onclick={() => ui.openPeek(c.id)} tabindex="-1">{c.title}</button>
    <span class="prog"><EpicProgress progress={epic.progress} chips /></span>
    {#if epic.proposal}<span class="chip waiting">plan waits on you</span>{/if}
    <span class="acts">
      {#if promotable}
        <button class="btn small" disabled={busy} onclick={promote} title="Put it on the board with its children not yet on now"
          >{c.horizon === 'now'
            ? `Move ${waiting.length} sub-item${waiting.length === 1 ? '' : 's'} to now`
            : waiting.length
              ? `Move to now with ${waiting.length} sub-item${waiting.length === 1 ? '' : 's'}`
              : 'Move to now'}</button
        >
      {/if}
    </span>
  </div>

  {#if open}
    <div class="kids" role="list" aria-label="Children of {c.id}">
      {#each epic.children as k (k.id)}<PlanRow card={k} {onplan} />{/each}
      {#if epic.proposal}
        {@const p = epic.proposal}
        <div class="proposal" data-proposal={p.decision_id}>
          <div class="phead">
            <Icon name="comment" size={13} />
            <span>Proposed plan · {p.items.length} {p.items.length === 1 ? 'item' : 'items'} · by {p.asked_by} · {ago(p.opened_at, clock.now)}</span>
            <a class="mono" href={decisionPath(p.decision_id)} onclick={link}>{p.decision_id}</a>
            <span class="grow"></span>
            <button class="btn primary small" disabled={busy} onclick={approve}>Approve and create</button>
            <button class="btn small" disabled={busy} onclick={() => (changing = !changing)} aria-expanded={changing}>Change it…</button>
          </div>
          {#each p.items as it (it.key)}
            <div class="ghost" role="listitem" aria-label="Proposed: {it.title}">
              <span class="key mono">{it.key}</span>
              <span class="gtitle">{it.title}</span>
              <span class="gfacts">
                <span>{it.type}</span>
                {#if it.repo}<span>{it.repo}</span>{/if}
                {#if it.blocked_by.length}<span>after {it.blocked_by.map((b) => p.items.find((x) => x.id === b)?.key ?? b).join(', ')}</span>{/if}
              </span>
            </div>
          {/each}
          {#if changing}
            <form class="change" onsubmit={sendBack}>
              <label class="sr-only" for="change-{p.decision_id}">What should change</label>
              <input id="change-{p.decision_id}" class="input" placeholder="What should change?" bind:value={note} />
              <button class="btn tonal small" type="submit" disabled={busy || !note.trim()}>Send</button>
            </form>
          {/if}
        </div>
      {/if}
      {#if !epic.children.length && !epic.proposal}<p class="empty">No children yet.</p>{/if}
    </div>
  {/if}
</div>

<style>
  .epic {
    border-bottom: 1px solid var(--line);
    background: var(--surface);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 44px;
    padding: 0 var(--s2) 0 4px;
    min-width: 0;
  }
  .row:hover {
    background: var(--surface-hover);
  }
  .row:focus-visible {
    outline: none;
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .handle {
    flex: none;
    display: inline-grid;
    place-items: center;
    width: 12px;
    height: 20px;
    color: var(--text-3);
    fill: currentColor;
    opacity: 0;
    cursor: grab;
    transition: opacity var(--fast) var(--ease);
  }
  .row:hover .handle,
  .row:focus-within .handle {
    opacity: 1;
  }
  .chev {
    all: unset;
    display: inline-grid;
    place-items: center;
    width: 18px;
    height: 18px;
    border-radius: var(--radius-sm);
    color: var(--text-3);
    cursor: pointer;
    transition: transform var(--fast) var(--ease);
  }
  .chev.shut {
    transform: rotate(-90deg);
  }
  .chev:focus-visible {
    outline: 2px solid var(--accent);
  }
  .pri {
    flex: none;
    display: inline-flex;
    width: 16px;
  }
  .id {
    flex: none;
    width: 62px;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .title {
    all: unset;
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: 500;
    cursor: pointer;
  }
  .title:hover {
    text-decoration: underline;
    text-decoration-color: var(--line-strong);
  }
  .prog {
    flex: none;
    min-width: 0;
  }
  .acts {
    display: flex;
    justify-content: flex-end;
    gap: 4px;
    flex: none;
    min-width: 220px;
  }
  .kids {
    display: grid;
    padding-left: 22px;
    border-top: 1px solid var(--line);
    background: var(--surface-sunken);
  }
  .kids :global(.row) {
    background: transparent;
  }
  .proposal {
    display: grid;
    padding: var(--s2) var(--s2) var(--s2) 4px;
    gap: 2px;
    border-bottom: 1px solid var(--line);
  }
  .phead {
    display: flex;
    align-items: center;
    gap: var(--s2);
    flex-wrap: wrap;
    min-height: 32px;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .phead a {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .grow {
    flex: 1;
  }
  .ghost {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 32px;
    padding: 0 var(--s2);
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius);
    color: var(--text-2);
    min-width: 0;
  }
  .key {
    flex: none;
    width: 62px;
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .gtitle {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .gfacts {
    display: flex;
    gap: var(--s2);
    flex: none;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .change {
    display: flex;
    gap: var(--s2);
    margin-top: 4px;
  }
  .change .input {
    flex: 1;
  }
  .empty {
    margin: 0;
    padding: var(--s2) var(--s3);
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  @media (max-width: 720px) {
    .row {
      flex-wrap: wrap;
      row-gap: 6px;
      padding: var(--s2) var(--s2) var(--s2) 4px;
    }
    .id {
      width: auto;
    }
    .prog,
    .acts {
      flex-basis: 100%;
      min-width: 0;
      justify-content: flex-start;
      padding-left: 26px;
    }
    .kids {
      padding-left: 0;
    }
    .gfacts {
      display: none;
    }
  }
</style>
