<script lang="ts">
  import type { Card } from '../../../lib/hub-types';
  import Avatar from '../../../lib/icons/Avatar.svelte';
  import PriorityIcon from '../../../lib/icons/PriorityIcon.svelte';
  import Icon from '../../../lib/icons/Icon.svelte';
  import CardFrame from '../../board/CardFrame.svelte';
  import { COLUMN_LABEL, day, hub } from '../hub.svelte';
  import { waitLine } from './waits';
  import ColumnIcon from './ColumnIcon.svelte';

  /** A commitment on the hub board: who has it, how far its parts got, what holds it, and its modules. */
  let { card }: { card: Card } = $props();

  const done = $derived(card.rollup.qa_verified + card.rollup.in_prod);
  const modules = $derived(card.modules.map((id) => hub.card(id)).filter((c) => !!c));
  const parent = $derived(hub.card(card.parent));
  const wait = $derived(waitLine(card, hub.name));
</script>

<CardFrame id={card.id} title={card.title} peeked={hub.peek === card.id} onopen={() => hub.open(card.id)}
  onkeydown={(e) => {
    if ((e.key === 'Enter' || e.key === ' ') && e.target === e.currentTarget) {
      e.preventDefault();
      hub.open(card.id);
    }
  }}
  data-card={card.id} data-column={card.column}>
  {#snippet trail()}
    {#if card.assignee}<Avatar who={card.assignee} label="Assignee: {hub.name(card.assignee)}" size={16} />{:else}<span class="nobody">Unassigned</span>{/if}
  {/snippet}

  {#if parent}<p class="parent">Module of <span class="key">{parent.id}</span> {parent.title}</p>{/if}

  <div class="facts">
    {#if card.priority !== 'none'}<span class="pri"><PriorityIcon priority={card.priority} /></span>{/if}
    {#if card.at_risk}<span class="chip critical" title={card.risk_reasons.join('; ')}><Icon name="flag" size={11} />At risk</span>{/if}
    {#if card.target_date}<span class="chip" title="Target date"><Icon name="clock" size={11} />{day(card.target_date)}</span>{/if}
    {#if card.jira_key}<span class="chip" title="Jira story{card.jira_status ? `: ${card.jira_status}` : ''}"><Icon name="ticket" size={11} />{card.jira_key}</span>{/if}
    {#if card.estimate}<span class="chip size">Size {card.estimate.toUpperCase()}</span>{/if}
    {#each card.labels.slice(0, 2) as l (l)}<span class="chip label"><Icon name="tag" size={10} />{l}</span>{/each}
    {#if card.labels.length > 2}<span class="chip label" title={card.labels.slice(2).join(', ')}>+{card.labels.length - 2}</span>{/if}
  </div>

  {#if card.blocked_by.length}<p class="blocked" title="Waits until {card.blocked_by.join(', ')} ships"><Icon name="block" size={12} /><span>Blocked by {card.blocked_by.join(', ')}</span></p>{/if}

  {#if wait}<p class="wait" title={wait.all}><Icon name="clock" size={12} /><span>{wait.text}</span>{#if wait.more}<b>+{wait.more}</b>{/if}</p>{/if}

  {#if modules.length}
    <ul class="modules" aria-label="Modules">
      {#each modules as m (m.id)}
        <li>
          <ColumnIcon column={m.column} />
          <button class="mod" onclick={() => hub.open(m.id)} title="{m.id} · {COLUMN_LABEL[m.column]}">{m.title}</button>
          {#if m.assignee}<Avatar who={m.assignee} label={hub.name(m.assignee)} size={14} />{/if}
        </li>
      {/each}
    </ul>
  {/if}

  {#if card.rollup.total}
    <div class="parts" title="{done} of {card.rollup.total} parts QA verified or in prod">
      <span class="track" role="progressbar" aria-label="Parts finished" aria-valuemin="0" aria-valuemax={card.rollup.total} aria-valuenow={done}
        ><span style:width="{(100 * done) / card.rollup.total}%"></span></span
      >
      <span class="n">{done}/{card.rollup.total} parts</span>
    </div>
  {/if}
</CardFrame>

<style>
  .nobody {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .parent {
    margin: -2px 0 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .facts {
    position: relative;
    z-index: 1;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
  }
  .facts:empty {
    display: none;
  }
  .pri {
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
  }
  .size {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  /* Labels read as tags: their icon on a soft tint. */
  .label {
    border-color: transparent;
    background: var(--surface-active);
    color: var(--text-2);
  }
  .blocked {
    position: relative;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 5px;
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  .blocked span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .wait {
    position: relative;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 5px;
    margin: 0;
    min-width: 0;
    color: var(--waiting-ink);
    font-size: var(--text-xs);
    font-weight: 500;
  }
  .wait span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .wait b {
    flex: none;
    font-weight: 600;
  }
  .modules {
    position: relative;
    z-index: 1;
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 4px 0 0;
    border-top: 1px solid var(--line);
    list-style: none;
  }
  .modules li {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    height: 22px;
  }
  .mod {
    all: unset;
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .mod:hover {
    color: var(--text);
    text-decoration: underline;
  }
  .mod:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .parts {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--text-3);
    font-size: var(--text-xs);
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
    background: var(--green);
  }
  .n {
    font-variant-numeric: tabular-nums;
  }
</style>
