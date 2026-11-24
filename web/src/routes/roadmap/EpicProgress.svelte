<script lang="ts">
  import type { Progress, Stage } from '../../lib/types';
  import { STAGE_LABEL } from '../../lib/stages';

  /** An epic's progress from loom's counts (CER-503). `chips` (the Roadmap's epic header, under the progress rows)
   *  keeps only the planning chips the owner acts on; `detail` (the epic page's sidebar, under its progress row)
   *  says what the sub-items and PRs are, in plain words, so the parts add up; otherwise the one progress number and
   *  a bar. */
  let { progress, detail = false, chips = false }: { progress: Progress; detail?: boolean; chips?: boolean } = $props();

  const parts = $derived(progress.parts);
  const by = (ss: Stage[]) => ss.reduce((n, s) => n + (progress.by_stage?.[s] ?? 0), 0);
  const sub = $derived(
    [
      [by(['in_prod']), 'live'],
      [by(['qa_verified']), 'tested'],
      [by(['building', 'in_pr', 'merged', 'on_qa']), 'being built'],
      [by(['planned']), 'not started'],
    ]
      .filter(([n]) => n)
      .map(([n, w]) => `${n} ${w}`)
      .join(', '),
  );
  const own = $derived((parts?.total ?? 0) > progress.children);
</script>

{#if chips}
  <span class="line chips">
    {#if progress.stage}<span class="chip" title="The epic's stage, rolled up from its own work and its children">{STAGE_LABEL[progress.stage]}</span>{/if}
    {#if progress.stuck}<span class="chip critical">{progress.stuck} stuck</span>{/if}
    {#if progress.proposed}<span class="chip">{progress.proposed} proposed</span>{/if}
  </span>
{:else if detail}
  <span class="facts">
    {#if progress.children}<span>Sub-items: {sub}</span>{/if}
    {#if own}<span>+ this item's own PR, one more part</span>{/if}
    {#if progress.prs_merged || progress.prs_open}<span>PRs {progress.prs_merged} merged · {progress.prs_open} open</span>{/if}
    {#if progress.proofs_total}<span class="muted">proofs across sub-items {progress.proofs_met}/{progress.proofs_total}</span>{/if}
  </span>
{:else if parts?.total}
  <span class="whole">
    <strong>{parts.words}</strong>
    <span class="bar" role="img" aria-label="{parts.pct}% of parts live"><span class="fill" style:width="{parts.pct}%"></span></span>
  </span>
{:else}
  <span class="muted">No sub-items yet</span>
{/if}

<style>
  .line {
    display: flex;
    align-items: center;
    gap: var(--s2);
    font-size: var(--text-sm);
    flex-wrap: wrap;
    min-width: 0;
  }
  .facts {
    display: grid;
    gap: 2px;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .whole {
    display: grid;
    gap: 4px;
    min-width: 0;
    font-size: var(--text-sm);
  }
  strong {
    font-weight: 500;
  }
  .muted {
    color: var(--text-3);
  }
  .bar {
    display: block;
    height: 4px;
    min-width: 80px;
    border-radius: var(--radius-pill);
    overflow: hidden;
    background: var(--surface-sunken);
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--accent);
  }
</style>
