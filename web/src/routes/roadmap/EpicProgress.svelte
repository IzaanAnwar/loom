<script lang="ts">
  import type { Progress, Stage } from '../../lib/types';
  import { STAGE_LABEL } from '../../lib/stages';

  /** An epic's children as counts and a bar: the solid part is what is done (QA verified or in prod), the lighter
   *  part what is in flight, the track what hasn't started. Recorded facts only, never a percentage. */
  let { progress, detail = false }: { progress: Progress; detail?: boolean } = $props();

  const by = (ss: Stage[]) => ss.reduce((n, s) => n + (progress.by_stage?.[s] ?? 0), 0);
  const done = $derived(progress.shipped ?? by(['qa_verified', 'in_prod']));
  const flight = $derived(by(['building', 'in_pr', 'merged', 'on_qa']));
  const planned = $derived(by(['planned']));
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
    {#if progress.children}
      <strong>{done} of {progress.children} shipped</strong>
      {#if flight}<span class="muted">{flight} in flight</span>{/if}
      {#if progress.stage}<span class="chip" title="The epic's stage, rolled up from its children">{STAGE_LABEL[progress.stage]}</span>{/if}
    {:else}<span class="muted">No sub-items yet</span>{/if}
    {#if progress.proofs_total}<span class="muted">proofs {progress.proofs_met}/{progress.proofs_total}</span>{/if}
    {#if progress.stuck}<span class="chip critical">{progress.stuck} stuck</span>{/if}
    {#if progress.proposed}<span class="chip">{progress.proposed} proposed</span>{/if}
  </span>
  {#if progress.children}
    <span class="bar" role="img" aria-label="{done} shipped, {flight} in flight, {planned} not started" title={summary}>
      {#if done}<span class="seg done" style:flex-grow={done}></span>{/if}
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
