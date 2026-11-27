<script lang="ts">
  import { dragHandle } from 'svelte-dnd-action';
  import type { WorkCard } from '../../lib/types';
  import { ui } from '../../lib/ui.svelte';
  import Avatar from '../../lib/icons/Avatar.svelte';
  import PriorityIcon from '../../lib/icons/PriorityIcon.svelte';
  import PrChip from '../../lib/icons/PrChip.svelte';
  import RepoIcon from '../../lib/icons/RepoIcon.svelte';
  import AgentState from '../../lib/icons/AgentState.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import { STAGE_LABEL, provenance } from '../../lib/stages';

  let { card }: { card: WorkCard } = $props();

  const session = $derived(card.owner ? (card.owner.session_name ?? `session ${card.owner.session_id.slice(0, 8)}`) : null);
  const open = () => ui.openPeek(card.id);
  const moved = $derived(provenance(card.stage_cause));
  // The newest PR by number, whatever order the server sent them in.
  const newest = $derived(card.prs.length ? [card.prs.reduce((a, b) => (b.number > a.number ? b : a))] : []);
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<article
  class="card"
  class:peeked={ui.peek === card.id}
  data-card={card.id}
  data-state={card.state}
  data-stage={card.stage}
  tabindex="0"
  aria-label="{card.id} {card.title}"
  onfocus={() => (ui.focused = card.id)}
>
  <div class="top">
    <span class="handle" use:dragHandle aria-label="Drag {card.id} to another state" title="Drag to move"
      ><svg viewBox="0 0 8 14" width="6" height="12" aria-hidden="true"
        ><circle cx="2" cy="2" r="1" /><circle cx="6" cy="2" r="1" /><circle cx="2" cy="7" r="1" /><circle cx="6" cy="7" r="1" /><circle
          cx="2"
          cy="12"
          r="1"
        /><circle cx="6" cy="12" r="1" /></svg
      ></span
    >
    {#if card.repo}<RepoIcon repo={card.repo} size={14} />{/if}
    <span class="id">{card.id}</span>
    <span class="grow"></span>
    {#if session}<Avatar who={session} kind="session" label="Owned by {session}" size={16} />{/if}
    {#if card.accountable_id}<Avatar who={card.accountable_id} label="Assignee: {card.accountable_id}" size={16} />{:else}<span class="id">unassigned</span>{/if}
  </div>

  <button class="title" onclick={open} tabindex="-1">{card.title}</button>

  <div class="facts">
    {#if card.priority !== 'none'}<span class="pri"><PriorityIcon priority={card.priority} /></span>{/if}
    <AgentState summary={card.exec_summary} />
    {#if card.worked_by?.length}<span class="chip ok" title="Working on it now: {card.worked_by.join(', ')}">{card.worked_by[0]}{card.worked_by.length > 1 ? ` +${card.worked_by.length - 1}` : ''} on it</span>{/if}
    {#each newest as pr (pr.url)}<PrChip {...pr} compact />{/each}{#if card.prs.length > 1}<span class="more-prs" title="{card.prs.length} PRs">+{card.prs.length - 1}</span>{/if}
    {#if !card.prs.length && card.pushed?.length}<span class="chip" title="Pushed, no PR yet: {card.pushed.map((p) => p.branch).join(', ')}"><Icon name="branch" size={11} />pushed · {card.pushed[0].commits} commit{card.pushed[0].commits === 1 ? '' : 's'}</span>{/if}
    {#if card.claimed_unproven}<span class="chip warning" data-unproven title="A report said “{card.claimed_unproven}”, but loom recorded no passing test run after the last edit">claimed, not proven</span>{/if}
    {#if card.tests_weakened}<span class="chip warning" data-weakened title="{card.tests_weakened}">tests weakened</span>{/if}
    {#if card.stale_hours}<span class="chip warning" title="No news for {card.stale_hours} hours, past its stage's normal time">no news {Math.round(card.stale_hours / 24)}d</span>{/if}
    {#if card.decisions_open || card.gates_open}
      {@const n = card.decisions_open}
      <span class="chip warning" title="Waiting on your answer">
        <Icon name="flag" size={11} />{n ? `${n} ${n === 1 ? 'decision' : 'decisions'}` : ''}{n && card.gates_open ? ' · ' : ''}{card.gates_open
          ? `${card.gates_open} ${card.gates_open === 1 ? 'gate' : 'gates'}`
          : ''}
      </span>
    {/if}
    {#if card.blocked}<span class="chip critical"><Icon name="block" size={11} />blocked</span>{/if}
    {#if ['merged', 'on_qa', 'qa_verified', 'in_prod'].includes(card.stage)}<span class="chip stage" title="Its stage">{STAGE_LABEL[card.stage]}</span>{/if}
    {#if card.stage === 'in_pr' && card.round}<span class="chip" title="Review rounds on its open PRs">round {card.round}</span>{/if}
    {#if card.paused}<span class="chip warning" title="Nothing runs on it and its newest handoff or run says paused">paused</span>{/if}
    {#if card.unverified}<span class="chip warning" title="In prod, but no passing QA verification after its last merge">not QA verified</span>{/if}
    {#if card.frozen}<span class="chip warning" title="Imported as {card.frozen.replace('_', ' ')}; nothing has happened on it in loom since">needs a look</span>{/if}
    {#if card.overridden || card.stage_cause?.accepted}<span class="chip warning" title={moved ?? 'Moved by hand'}
        >{card.stage_cause?.accepted ? 'accepted' : `moved to ${STAGE_LABEL[card.stage]}`}</span
      >{/if}
    {#each card.conflicts as c (c)}<span class="chip warning" title="Another live run also claims {c}">conflict: {c}</span>{/each}
    {#each card.areas as a (a)}<span class="chip label"><span class="dot"></span>{a}</span>{/each}
    {#if card.released_in}<span class="chip ok"><Icon name="rocket" size={11} />{card.released_in}</span>{/if}
  </div>

  {#if card.proofs_total}
    {@const pct = (100 * card.proofs_done) / card.proofs_total}
    <div class="proof" class:complete={card.proofs_done === card.proofs_total} title="{card.proofs_done} of {card.proofs_total} proofs met">
      <span class="track" role="progressbar" aria-label="Proofs met" aria-valuemin="0" aria-valuemax={card.proofs_total} aria-valuenow={card.proofs_done}
        ><span style:width="{pct}%"></span></span
      >
      <span class="n">{card.proofs_done}/{card.proofs_total} proofs</span>
    </div>
  {/if}
</article>

<style>
  .card {
    position: relative;
    display: grid;
    gap: 6px;
    padding: 8px 10px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    cursor: default;
    transition:
      border-color var(--fast) var(--ease),
      background var(--fast) var(--ease),
      box-shadow var(--medium) var(--ease);
  }
  .card:hover {
    border-color: var(--line-strong);
  }
  .card:focus-visible {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .card.peeked {
    border-color: var(--accent);
  }
  .top {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .handle {
    position: absolute;
    z-index: 2;
    left: 1px;
    top: 9px;
    display: inline-grid;
    place-items: center;
    width: 10px;
    height: 16px;
    color: var(--text-3);
    fill: currentColor;
    opacity: 0;
    cursor: grab;
    transition: opacity var(--fast) var(--ease);
  }
  .card:hover .handle,
  .card:focus-within .handle {
    opacity: 1;
  }
  .id {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .grow {
    flex: 1;
  }
  .title {
    all: unset;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    color: var(--text);
    font-weight: 500;
    line-height: 1.35;
    cursor: pointer;
    overflow-wrap: anywhere;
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
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
  }
  .pri {
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
  }
  .label {
    color: var(--text-2);
  }
  .label .dot {
    color: var(--text-3);
  }
  .proof {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--text-xs);
    color: var(--text-3);
  }
  .track {
    flex: 1;
    height: 3px;
    border-radius: 2px;
    background: var(--surface-active);
    overflow: hidden;
  }
  .track span {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width var(--slow) var(--ease);
  }
  .complete .track span {
    background: var(--green);
  }
  .complete .n {
    color: var(--green-ink);
  }
  .n {
    font-variant-numeric: tabular-nums;
  }
  .more-prs {
    font-size: var(--text-xs);
    color: var(--text-2);
    font-weight: 600;
  }
</style>
