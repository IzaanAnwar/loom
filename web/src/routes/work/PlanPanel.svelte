<script lang="ts">
  import { api, ApiError } from '../../lib/api';
  import { link, workPath } from '../../lib/router.svelte';
  import type { BurnUp, LivePlan, PlanReport } from '../../lib/types';
  import Lines from '../../lib/charts/Lines.svelte';
  import { shortDay } from '../../lib/charts/scale';

  /** LOOM-489/491: the item's approved plan, live, in one line a manager reads (status, likely and latest dates, how
   * much is done), the items with where each stands, the plan's open problems once, and the management report as a
   * document to copy, download or record as sent. */
  let { id }: { id: string } = $props();
  /** LOOM-589: the plan's burn-up: its scope and what reached prod, day by day. */
  let burn = $state<BurnUp | null>(null);
  $effect(() => {
    const want = id;
    void api.burnUp(want).then((b) => want === id && (burn = b), () => (burn = null));
  });

  let plan = $state<LivePlan | null>(null);
  let report = $state<PlanReport | null>(null);
  let open = $state(false);
  let sent = $state('');
  let error = $state<string | null>(null);
  /** No approved plan is a 404 and shows nothing; any other failure says so quietly instead of vanishing. */
  const failed = (e: unknown) => {
    if (!(e instanceof ApiError && e.status === 404)) error = (e as Error).message;
  };
  $effect(() => {
    const want = id;
    error = null;
    api.livePlan(want).then((p) => want === id && (plan = p), (e) => want === id && ((plan = null), failed(e)));
    api.planReport(want).then((r) => want === id && (report = r), (e) => want === id && ((report = null), failed(e)));
  });
  async function record() {
    report = await api.recordPlanReport(id);
    sent = 'Recorded as sent: the next report says what moved since now.';
  }
  async function copy() {
    if (report) await navigator.clipboard.writeText(report.markdown);
    sent = 'Copied as Markdown.';
  }
  const download = $derived(report ? `data:text/markdown;charset=utf-8,${encodeURIComponent(report.markdown)}` : '');
  const problems = $derived(plan ? plan.report.findings.filter((f) => !f.accepted) : []);
  const tone = (s: string) => (s === 'Red' ? 'critical' : s === 'Amber' ? 'warning' : 'good');
  const word = (s: string) => (s === 'Green' ? 'On plan' : s === 'Amber' ? 'At risk' : 'Late');
</script>

{#if plan}
  <section class="sec" aria-labelledby="plan-h">
    <h2 id="plan-h" class="section-title">Plan</h2>
    {#if burn && burn.days.length > 1}
      <div class="burn" data-burnup>
        <Lines
          title="Burn-up"
          note="items in the plan and in prod"
          labels={burn.days.map((d) => shortDay(d))}
          series={[
            { key: 'scope', label: 'Scope', values: burn.scope, dashed: true },
            { key: 'done', label: 'In prod', values: burn.done },
          ]}
          height={140}
        />
      </div>
    {/if}
    <p class="line" data-plan-line>
      {#if report}<span class="chip {tone(report.status)}">{word(report.status)}</span>{/if}
      {#if report?.likely}<span>likely done <strong>{report.likely}</strong>{report.latest && report.latest !== report.likely ? ` (at the latest ${report.latest})` : ''}</span>{:else}<span>done</span>{/if}
      {#if report && report.status !== 'Green'}<span class="why">{report.why}</span>{/if}
    </p>
    {#each plan.phases as p (p.key)}
      <div class="phase">
        <strong>{p.title}</strong>
        <span class="muted">{p.exit}</span>
      </div>
    {/each}
    <ul class="rows">
      {#each plan.items as i (i.key)}
        <li>
          {#if i.child}<a href={workPath(i.child)} onclick={link} class="t">{i.title}</a>{:else}<span class="t">{i.title}</span>{/if}
          <span class="muted">{i.stage ? i.stage.replace('_', ' ') : 'not created'} · owner {i.accountable ?? 'unassigned'}{plan.report.forecast.critical_path.includes(i.key) ? ' · sets the finish date' : ''}</span>
        </li>
      {/each}
    </ul>
    {#if problems.length && !open}
      <ul class="rows findings">
        {#each problems as f (f.id)}<li class={f.severity === 'block' ? 'block' : 'warn'}>{f.text}</li>{/each}
      </ul>
    {/if}
    <div class="actions">
      <button class="btn small" onclick={() => (open = !open)} aria-expanded={open}>{open ? 'Hide' : 'Management report'}</button>
      {#if open && report}
        <button class="btn small ghost" onclick={() => void copy()}>Copy</button>
        <a class="btn small ghost" href={download} download="{id}-report.md">Download</a>
        <button class="btn small ghost" onclick={() => void record()}>Record as sent</button>
      {/if}
    </div>
    {#if sent}<p class="muted" role="status">{sent}</p>{/if}
    {#if open && report}
      <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server's Markdown renderer (pulldown-cmark + ammonia) -->
      <article class="md report" data-report>{@html report.html}</article>
    {/if}
  </section>
{:else if error}
  <p class="plan-err" role="status">The plan is unavailable: {error}</p>
{/if}

<style>
  .burn {
    margin: var(--s2) 0 var(--s3);
  }
  .plan-err {
    margin: var(--s2) 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 8px;
    margin: 0 0 8px;
  }
  .why {
    flex-basis: 100%;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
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
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .report {
    margin-top: 12px;
    padding: 16px 20px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    max-width: 72ch;
    overflow-x: auto;
  }
  .report :global(table) {
    border-collapse: collapse;
  }
  .report :global(th),
  .report :global(td) {
    border: 1px solid var(--line);
    padding: 4px 8px;
    text-align: left;
  }
  .chip {
    font-size: var(--text-xs);
    font-weight: 600;
    padding: 1px 6px;
    border-radius: var(--radius);
  }
  .chip.good {
    color: var(--success-ink);
    background: var(--success-soft);
  }
  .chip.warning {
    color: var(--warning-ink);
    background: var(--amber-soft);
  }
  .chip.critical {
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .findings .block {
    color: var(--critical-ink);
  }
  .findings .warn {
    color: var(--warning-ink);
  }
</style>
