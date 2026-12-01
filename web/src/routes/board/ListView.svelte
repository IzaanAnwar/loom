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
  import ListGroups from './ListGroups.svelte';

  /** The same cards as the board, one dense row each, in groups with a heading and a count. */
  let { groups }: { groups: { key: string; label: string; state?: WorkCard['state']; stage?: WorkCard['stage']; cards: WorkCard[] }[] } = $props();
  /** A parent with no PR of its own shows its children's (kept apart, so none counts twice). */
  const prsOf = (c: WorkCard) => (c.prs.length ? c.prs : (c.child_prs ?? []));
</script>

<ListGroups
  groups={groups.map((g) => ({ key: g.key, label: g.label, items: g.cards }))}
  id={(c) => c.id}
  title={(c) => c.title}
  active={(c) => ui.peek === c.id}
  onfocus={(c) => (ui.focused = c.id)}
  rowAttrs={(c) => ({ 'data-state': c.state })}
>
  {#snippet icon(key: string)}
    {@const g = groups.find((g) => g.key === key)}
    {#if g?.state}<StatusIcon state={g.state} stage={g.stage} />{/if}
  {/snippet}
  {#snippet row(c: WorkCard)}
      <span class="pri"><PriorityIcon priority={c.priority} /></span>
      <span class="id">{c.id}</span>
      <StatusIcon state={c.state} stage={c.stage} />
      <button class="title" tabindex="-1" onclick={() => ui.openPeek(c.id)}>{c.title}</button>
      <span class="facts">
        <AgentState summary={c.exec_summary} />
        {#if c.blocked}<span class="chip critical"><Icon name="block" size={11} />blocked</span>{/if}
        {#if c.decisions_open || c.gates_open}<span class="chip waiting" title="Waiting on your answer"><Icon name="flag" size={11} />{c.decisions_open + c.gates_open}</span>{/if}
        {#each prsOf(c) as pr (pr.url)}<PrChip {...pr} compact />{/each}
        {#each c.areas as a (a)}<span class="chip label wide"><span class="dot"></span>{a}</span>{/each}
        {#if c.proofs_total}<span class="proofs wide" title="Proofs met">{c.proofs_done}/{c.proofs_total}</span>{/if}
      </span>
      {#if c.repo}<span class="wide"><RepoIcon repo={c.repo} size={16} /></span>{/if}
      {#if c.accountable_id}<Avatar who={c.accountable_id} label="Assignee: {c.accountable_id}" size={18} />{:else}<span class="nobody faint">unassigned</span>{/if}
      <span class="when" title={c.state_since ?? c.created_at}>{ago(c.state_since ?? c.created_at, clock.now)}</span>
  {/snippet}
  {#snippet empty()}No items match. Clear a filter, or press <kbd>C</kbd> to create one.{/snippet}
</ListGroups>

<style>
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

  @media (max-width: 900px) {
    .wide {
      display: none;
    }
  }
</style>
