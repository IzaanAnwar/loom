<script lang="ts">
  import type { EpicRow } from '../../lib/types';
  import { link, workPath } from '../../lib/router.svelte';
  import Icon from '../../lib/icons/Icon.svelte';

  /** CER-503: one epic as one row, the same on the Roadmap, Home and the epic's page: its short title, a bar and
   *  the percent of its parts live, "8 of 21 parts live", the ready-to-ship date (or "no date yet: no plan"), and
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

<div class="prow" data-epic-row={row.work.id} data-status={row.status}>
  {#if !titled}
    <span class="t">Progress</span>
  {:else if linked}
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
