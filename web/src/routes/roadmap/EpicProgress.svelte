<script lang="ts">
  import type { Progress, Stage } from '../../lib/types';
  import { STAGE_LABEL } from '../../lib/stages';

  /** An epic's parts (CER-503) as one line and a bar: solid is live in prod, hatched is tested and waiting to go
   *  live, the outline is being built, the track hasn't started. The words come from loom, the same everywhere. */
  let { progress, detail = false }: { progress: Progress; detail?: boolean } = $props();

  const parts = $derived(progress.parts);
  const live_ = $derived(parts?.live ?? 0);
  const tested = $derived(parts?.tested ?? 0);
  const flight = $derived(parts?.started ?? 0);
  const planned = $derived(Math.max(0, (parts?.total ?? 0) - live_ - tested - flight));
  const FLOW: Stage[] = ['in_prod', 'qa_verified', 'on_qa', 'merged', 'in_pr', 'building', 'planned'];
  const summary = $derived(
    FLOW.map((s) => ({ s, n: progress.by_stage?.[s] ?? 0 }))
      .filter((p) => p.n)
      .map((p) => `${p.n} ${STAGE_LABEL[p.s].toLowerCase()}`)
      .join(', '),
  );
</script>

<div class="progress" class:detail>
  <span class="line">
    {#if parts?.total}
      <strong>{parts.words}</strong>
      {#if flight}<span class="muted">{flight} being built</span>{/if}
      {#if progress.stage}<span class="chip" title="The epic's stage, rolled up from its children">{STAGE_LABEL[progress.stage]}</span>{/if}
    {:else}<span class="muted">No sub-items yet</span>{/if}
    {#if progress.proofs_total}<span class="muted">proofs {progress.proofs_met}/{progress.proofs_total}</span>{/if}
    {#if progress.stuck}<span class="chip critical">{progress.stuck} stuck</span>{/if}
    {#if progress.proposed}<span class="chip">{progress.proposed} proposed</span>{/if}
  </span>
  {#if parts?.total}
    <span class="bar" role="img" aria-label="{live_} live, {tested} tested, {flight} being built, {planned} not started" title={summary}>
      {#if live_}<span class="seg done" style:flex-grow={live_}></span>{/if}
      {#if tested}<span class="seg tested" style:flex-grow={tested}></span>{/if}
      {#if flight}<span class="seg flight" style:flex-grow={flight}></span>{/if}
      {#if planned}<span class="seg planned" style:flex-grow={planned}></span>{/if}
    </span>
  {/if}
  {#if detail}
    <span class="facts muted">
      {#if progress.prs_merged || progress.prs_open}<span>PRs {progress.prs_merged} merged · {progress.prs_open} open</span>{/if}
      {#if progress.released}<span>{progress.released} released</span>{/if}
      {#if summary}<span>{summary}</span>{/if}
    </span>
  {/if}
</div>

<style>
  .progress {
    display: grid;
    gap: 4px;
    min-width: 0;
  }
  .line {
    display: flex;
    align-items: center;
    gap: var(--s2);
    font-size: var(--text-sm);
    white-space: nowrap;
    overflow: hidden;
  }
  .detail .line {
    flex-wrap: wrap;
  }
  strong {
    font-weight: 500;
  }
  .muted {
    color: var(--text-3);
  }
  .bar {
    display: flex;
    gap: 2px;
    height: 4px;
    min-width: 80px;
    border-radius: var(--radius-pill);
    overflow: hidden;
    background: var(--surface-sunken);
  }
  .seg {
    flex-basis: 0;
    min-width: 3px;
  }
  .done {
    background: var(--accent);
  }
  .tested {
    background: repeating-linear-gradient(135deg, var(--accent) 0 2px, var(--accent-soft) 2px 4px);
  }
  .flight {
    background: var(--accent-soft);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .planned {
    background: transparent;
  }
  .facts {
    display: flex;
    gap: var(--s3);
    flex-wrap: wrap;
    font-size: var(--text-xs);
  }
</style>
