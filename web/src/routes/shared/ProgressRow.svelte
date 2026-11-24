<script lang="ts">
  import type { EpicRow } from '../../lib/types';
  import { link, workPath } from '../../lib/router.svelte';

  /** CER-503: one epic as one row, the same on the Roadmap, Home and the epic's page: its short title, a bar and
   *  the percent of its parts live, "8 of 21 parts live", the plan's date (or "no date yet: no plan"), and one
   *  status. The numbers and words come from loom (`ops::epic_rows`); nothing is computed here. */
  let { row, linked = true, titled = true }: { row: EpicRow; linked?: boolean; titled?: boolean } = $props();

  const pct = $derived(row.parts.pct);
  const tone = $derived(row.status === 'at_risk' ? 'warning' : row.status === 'not_started' ? 'muted' : 'ok');
  const word = $derived(
    row.status === 'at_risk' ? 'at risk' : row.status === 'on_track' ? 'on track' : row.status === 'done_this_week' ? 'done this week' : row.status === 'done' ? 'done' : 'not started',
  );
  const live = $derived(`${row.parts.live} of ${row.parts.total} part${row.parts.total === 1 ? '' : 's'} live`);
</script>

<div class="prow" data-epic-row={row.work.id} data-status={row.status}>
  {#if !titled}
    <span class="t">Progress</span>
  {:else if linked}
    <a class="t" href={workPath(row.work.id)} onclick={link} title={row.work.title}>{row.title}</a>
  {:else}
    <span class="t" title={row.work.title}>{row.title}</span>
  {/if}
  <span class="bar" role="img" aria-label="{pct}% of parts live">
    <span class="fill" style:width="{pct}%"></span>
  </span>
  <span class="pct">{pct}%</span>
  <span class="live">{live}</span>
  <span class="when" class:muted={row.when.startsWith('no date')}>{row.when}</span>
  <span class="status {tone}">
    {#if row.status === 'at_risk'}<span aria-hidden="true">⚠ </span>{/if}{word}{#if row.reasons.length}: {row.reasons.join('; ')}{/if}
  </span>
</div>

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
  .fill {
    display: block;
    height: 100%;
    background: var(--accent);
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
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .status.warning {
    color: var(--warning-ink);
    font-weight: 500;
  }
  .status.ok {
    color: var(--text-2);
  }
  .status.muted {
    color: var(--text-2);
  }
  @media (max-width: 720px) {
    .prow {
      grid-template-columns: 1fr auto;
      gap: 2px var(--s2);
      padding: var(--s2);
    }
    .t {
      grid-column: 1 / -1;
      min-height: 32px;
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
