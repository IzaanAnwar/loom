<script lang="ts">
  import { api } from '../../lib/api';
  import { link, workPath } from '../../lib/router.svelte';
  import type { LivePlan } from '../../lib/types';

  /** CER-489: the item's approved plan, live: phases with their checkpoints, items and their stages, the forecast of
   * what is left against the approved baseline, and the findings that hold today. */
  let { id }: { id: string } = $props();

  let plan = $state<LivePlan | null>(null);
  $effect(() => {
    const want = id;
    api
      .livePlan(want)
      .then((p) => {
        if (want === id) plan = p;
      })
      .catch(() => {
        plan = null;
      });
  });
  let report = $state<string | null>(null);
  async function showReport() {
    report = (await api.planReport(id)).markdown;
  }
  const blocks = $derived(plan ? plan.report.findings.filter((f) => f.severity === 'block' && !f.accepted) : []);
  const warns = $derived(plan ? plan.report.findings.filter((f) => f.severity === 'warn' || f.accepted) : []);
</script>

{#if plan}
  <section class="sec" aria-labelledby="plan-h">
    <h2 id="plan-h" class="section-title">Plan</h2>
    <p class="muted">
      Forecast P50 {plan.report.forecast.p50} · P85 {plan.report.forecast.p85} working days left
      {#if plan.baseline}· approved at P50 {plan.baseline.p50}{/if}
      {#if plan.slip !== null && plan.slip !== undefined}· <span class={plan.slip > 0 ? 'late' : 'ok'}>{plan.slip > 0 ? '+' : ''}{plan.slip} days against it</span>{/if}
    </p>
    {#each plan.phases as p (p.key)}
      <div class="phase">
        <strong>{p.title}</strong>
        <span class="muted">{p.exit}</span>
        {#each p.checkpoints as [key, proven] (key)}
          <span class="chip {proven ? 'ok' : 'open'}">{key}: {proven ? 'proven' : 'open'}</span>
        {/each}
      </div>
    {/each}
    <ul class="rows">
      {#each plan.items as i (i.key)}
        <li>
          {#if i.child}<a class="mono" href={workPath(i.child)} onclick={link}>{i.child}</a>{:else}<span class="mono muted">not created</span>{/if}
          <span class="t">{i.title}</span>
          <span class="muted">{i.stage ? i.stage.replace('_', ' ') : ''} · {i.accountable ?? 'no owner'}{plan.report.forecast.critical_path.includes(i.key) ? ' · critical path' : ''}</span>
        </li>
      {/each}
    </ul>
    <button class="btn small ghost" onclick={() => void showReport()}>Management report</button>
    {#if report}<pre class="report">{report}</pre>{/if}
    {#if blocks.length || warns.length}
      <ul class="rows findings">
        {#each [...blocks, ...warns] as f (f.id)}
          <li class={f.severity === 'block' && !f.accepted ? 'block' : 'warn'}>{f.text}{f.accepted ? ' (accepted)' : ''}</li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<style>
  .phase {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 10px;
    align-items: baseline;
    margin: 6px 0;
  }
  .rows {
    list-style: none;
    padding: 0;
    margin: 8px 0;
  }
  .rows li {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 10px;
    padding: 3px 0;
  }
  .t {
    flex: 1;
    min-width: 12ch;
  }
  .report {
    white-space: pre-wrap;
    font-size: 13px;
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 10px;
    max-width: 100%;
    overflow-x: auto;
  }
  .chip {
    font-size: 12px;
    padding: 1px 6px;
    border: 1px solid var(--border);
    border-radius: 4px;
  }
  .chip.ok,
  .ok {
    color: var(--ok);
  }
  .late,
  .findings .block {
    color: var(--critical);
  }
  .findings .warn {
    color: var(--warning);
  }
</style>
