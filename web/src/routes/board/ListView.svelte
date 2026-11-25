<script lang="ts">
  import type { WorkCard } from '../../lib/types';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { ui } from '../../lib/ui.svelte';
  import Avatar from '../../lib/icons/Avatar.svelte';
  import PriorityIcon from '../../lib/icons/PriorityIcon.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import PrChip from '../../lib/icons/PrChip.svelte';
  import RepoIcon from '../../lib/icons/RepoIcon.svelte';
  import AgentState from '../../lib/icons/AgentState.svelte';
  import Icon from '../../lib/icons/Icon.svelte';

  /** The same cards as the board, one dense row each, in groups with a heading and a count. */
  let { groups }: { groups: { key: string; label: string; state?: WorkCard['state']; cards: WorkCard[] }[] } = $props();

  let closed = $state<Record<string, boolean>>({});
</script>

<div class="list" role="list">
  {#each groups as g (g.key)}
    <section class="group" aria-label="{g.label}, {g.cards.length}">
      <button class="gh" onclick={() => (closed[g.key] = !closed[g.key])} aria-expanded={!closed[g.key]}>
        <span class="chev" class:shut={closed[g.key]}><Icon name="down" size={12} /></span>
        {#if g.state}<StatusIcon state={g.state} />{/if}
        <span class="gl">{g.label}</span>
        <span class="count">{g.cards.length}</span>
      </button>
      {#if !closed[g.key]}
        {#each g.cards as c (c.id)}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div
            class="row"
            class:peeked={ui.peek === c.id}
            role="listitem"
            data-card={c.id}
            data-state={c.state}
            tabindex="0"
            aria-label="{c.id} {c.title}"
            onfocus={() => (ui.focused = c.id)}
          >
            <span class="pri"><PriorityIcon priority={c.priority} /></span>
            <span class="id">{c.id}</span>
            <StatusIcon state={c.state} />
            <button class="title" tabindex="-1" onclick={() => ui.openPeek(c.id)}>{c.title}</button>
            <span class="facts">
              <AgentState summary={c.exec_summary} />
              {#if c.blocked}<span class="chip critical"><Icon name="block" size={11} />blocked</span>{/if}
              {#if c.decisions_open || c.gates_open}<span class="chip warning"><Icon name="flag" size={11} />{c.decisions_open + c.gates_open}</span>{/if}
              {#each c.prs as pr (pr.url)}<PrChip {...pr} compact />{/each}
              {#each c.areas as a (a)}<span class="chip label wide"><span class="dot"></span>{a}</span>{/each}
              {#if c.proofs_total}<span class="proofs wide" title="Proofs met">{c.proofs_done}/{c.proofs_total}</span>{/if}
            </span>
            {#if c.repo}<span class="wide"><RepoIcon repo={c.repo} size={16} /></span>{/if}
            {#if c.accountable_id}<Avatar who={c.accountable_id} label="Assignee: {c.accountable_id}" size={18} />{:else}<span class="nobody faint">unassigned</span>{/if}
            <span class="when" title={c.state_since ?? c.created_at}>{ago(c.state_since ?? c.created_at, clock.now)}</span>
          </div>
        {/each}
      {/if}
    </section>
  {:else}
    <p class="empty">No items match. Clear a filter, or press <kbd>C</kbd> to create one.</p>
  {/each}
</div>

<style>
  .list {
    padding-bottom: var(--s8);
  }
  .gh {
    all: unset;
    position: sticky;
    top: 0;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: var(--s2);
    width: 100%;
    box-sizing: border-box;
    height: 34px;
    padding: 0 var(--s4);
    background: var(--surface-sunken);
    border-bottom: 1px solid var(--line);
    font-weight: 500;
    cursor: pointer;
  }
  .gh:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .chev {
    display: inline-flex;
    color: var(--text-3);
    transition: transform var(--fast) var(--ease);
  }
  .chev.shut {
    transform: rotate(-90deg);
  }
  .row {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: var(--row);
    padding: 0 var(--s4);
    border-bottom: 1px solid var(--line);
    transition: background var(--fast) var(--ease);
  }
  .row:hover {
    background: var(--surface-hover);
  }
  .row:focus-visible,
  .row.peeked {
    outline: none;
    background: var(--surface-active);
  }
  .row:focus-visible::before {
    content: '';
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    width: 2px;
    background: var(--accent);
  }
  .pri {
    display: inline-flex;
    width: 16px;
  }
  .id {
    flex: none;
    width: 52px;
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
    /* A long agent summary gives way before the row runs off a phone. */
    flex: 0 1 auto;
    min-width: 0;
    max-width: 60%;
    overflow: hidden;
  }
  .proofs {
    font-size: var(--text-xs);
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .nobody {
    font-size: var(--text-xs);
  }
  .when {
    flex: none;
    width: 28px;
    text-align: right;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .empty {
    padding: var(--s8) var(--s4);
    color: var(--text-2);
    text-align: center;
  }
  @media (max-width: 900px) {
    .wide {
      display: none;
    }
  }
</style>
