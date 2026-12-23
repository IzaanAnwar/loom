<script lang="ts">
  import type { EpicRow } from '../../lib/types';
  import { link, workPath } from '../../lib/router.svelte';
  import Icon from '../../lib/icons/Icon.svelte';

  /** LOOM-503: one epic as one row, the same on the Roadmap, Home and the epic's page: its short title, a bar and
   *  the percent of its parts live, "8 of 21 parts live", the date (or who owes the plan), and
   *  one status word. An at-risk row says why on a full-width line of its own, never clipped. The numbers and words
   *  come from loom (`ops::epic_rows`); nothing is computed here. */
  let { row, linked = true, titled = true }: { row: EpicRow; linked?: boolean; titled?: boolean } = $props();

  const live = $derived(`${row.parts.live} of ${row.parts.total} part${row.parts.total === 1 ? '' : 's'} live`);
  const WORD: Record<EpicRow['status'], string> = {
    at_risk: 'at risk',
    waiting: 'waits',
    on_track: 'on track',
    done_this_week: 'done this week',
    done: 'done',
    not_started: 'not started',
  };
  const word = $derived(row.status === 'waiting' ? `waits on ${row.waiting_on ?? 'the owner'}` : WORD[row.status]);
</script>

{#if !titled}
  <!-- An item's own page and peek: two plain lines that wrap in a narrow panel, one progress figure. -->
  <div class="prow stacked" data-epic-row={row.work.id} data-status={row.status}>
    <span class="t">Progress</span>
    <div class="lines">
      <p class="l1">
        <span class="bar" role="img" aria-label="{row.parts.pct}% of parts live"><span class="fill" style:width="{row.parts.pct}%"></span></span>
        <span>{live}</span>
      </p>
      <p class="l2">
        <span class:muted={row.when.startsWith('no date')}>{row.when}</span>
        <span class="status" class:risk={row.status === 'at_risk'} class:wait={row.status === 'waiting'}>
          {#if row.status === 'at_risk'}<Icon name="flag" size={12} />{/if}<span>{word}</span>
        </span>
      </p>
      {#if row.status === 'at_risk' && row.reasons.length}<p class="why">{row.reasons.join('; ')}</p>{/if}
    </div>
  </div>
{:else}
<div class="prow" data-epic-row={row.work.id} data-status={row.status}>
  {#if linked}
    <a class="t" href={workPath(row.work.id)} onclick={link} title={row.work.title}>{row.title}</a>
  {:else}
    <span class="t" title={row.work.title}>{row.title}</span>
  {/if}
  <span class="bar" role="img" aria-label="{row.parts.pct}% of parts live">
    <span class="fill" style:width="{row.parts.pct}%"></span>
  </span>
  <span class="pct">{row.parts.pct}%</span>
  <span class="live">{live}</span>
  <span class="when" class:muted={row.when.startsWith('no date')}>{row.when}</span>
  <span class="status" class:risk={row.status === 'at_risk'} class:wait={row.status === 'waiting'}>
    {#if row.status === 'at_risk'}<Icon name="flag" size={12} />{/if}<span>{word}</span>
  </span>
  {#if row.status === 'at_risk' && row.reasons.length}
    <p class="why">{row.reasons.join('; ')}</p>
  {/if}
</div>
{/if}

<style>
  .prow {
    display: grid;
    grid-template-columns: minmax(140px, 1.4fr) 120px 40px minmax(110px, auto) minmax(150px, auto) minmax(0, 1.6fr);
    align-items: center;
    gap: var(--s2) var(--s3);
    min-height: 44px;
    padding: var(--s1) var(--s2);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .t {
    font-weight: 500;
    color: inherit;
    text-decoration: none;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-height: 44px;
    display: flex;
    align-items: center;
  }
  a.t:hover {
    text-decoration: underline;
  }
  a.t:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .bar {
    display: block;
    height: 6px;
    border-radius: var(--radius-pill);
    background: var(--surface-sunken);
    overflow: hidden;
  }
  /* Progress fills green, like the cards' proofs: the accent is for the primary action and selection. */
  .fill {
    display: block;
    height: 100%;
    background: var(--green);
  }
  .pct {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    text-align: right;
  }
  .live,
  .when {
    color: var(--text-2);
    white-space: nowrap;
  }
  .muted {
    color: var(--text-3);
  }
  .status {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    color: var(--text-2);
    white-space: nowrap;
  }
  .status.risk {
    color: var(--warning-ink);
    font-weight: 600;
  }
  .status.wait {
    color: var(--text);
    font-weight: 500;
  }
  .why {
    grid-column: 1 / -1;
    margin: 0;
    color: var(--warning-ink);
    font-size: var(--text-sm);
    white-space: normal;
  }
  .stacked {
    grid-template-columns: 88px minmax(0, 1fr);
    align-items: start;
    padding: var(--s2) var(--s3);
  }
  .stacked .t {
    min-height: 0;
    color: var(--text-2);
    font-weight: 500;
  }
  .lines {
    display: grid;
    gap: 4px;
    min-width: 0;
  }
  .lines p {
    margin: 0;
  }
  .l1 {
    display: flex;
    align-items: center;
    gap: var(--s2);
    font-weight: 500;
  }
  .l1 .bar {
    flex: none;
    width: 120px;
  }
  .l2 {
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .l2 .status {
    display: inline;
    white-space: normal;
  }
  .l2 .status::before {
    content: '· ';
    color: var(--text-3);
  }
  .l2 .status :global(svg) {
    vertical-align: -2px;
  }
  @media (max-width: 720px) {
    .prow {
      grid-template-columns: 1fr auto;
      gap: 2px var(--s2);
      padding: var(--s2);
    }
    .t {
      grid-column: 1 / -1;
    }
    .bar {
      grid-column: 1;
    }
    .pct {
      grid-column: 2;
    }
    .live,
    .when,
    .status {
      grid-column: 1 / -1;
      white-space: normal;
    }
  }
</style>
