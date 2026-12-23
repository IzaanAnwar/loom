<script lang="ts">
  import { onDestroy } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { throttle } from '../../lib/throttle';
  import { STAGE_LABEL } from '../../lib/stages';
  import Columns from '../../lib/charts/Columns.svelte';
  import Scatter from '../../lib/charts/Scatter.svelte';
  import Strip from '../../lib/charts/Strip.svelte';
  import { compact, duration, shortDay } from '../../lib/charts/scale';
  import DataTable from '../../lib/table/DataTable.svelte';
  import type { Column } from '../../lib/table/column';
  import IdRef from '../../lib/IdRef.svelte';
  import ListPanel from '../../lib/ListPanel.svelte';
  import { ui } from '../../lib/ui.svelte';
  import type { FlowView } from '../../lib/types';

  /** LOOM-582: the flow as charts that open the items behind them: weekly throughput, cycle time, aging work, the
   *  forecast for what is on now, DORA's numbers and cost per item. */
  let { weeks }: { weeks: number } = $props();
  let flow = $state<FlowView | null>(null);
  let failed = $state(false);
  let list = $state<{ title: string; rows: { id: string; title: string; meta?: string }[] } | null>(null);
  // The newest read wins (a weeks change while an older read is out), and nothing lands after the page is left.
  let req = 0;
  let alive = true;
  onDestroy(() => (alive = false));
  async function load() {
    const mine = ++req;
    try {
      const f = await api.flow(weeks);
      if (alive && mine === req) {
        flow = f;
        failed = false;
      }
    } catch {
      if (alive && mine === req) failed = true;
    }
  }
  $effect(() => {
    void weeks;
    void load();
  });
  const later = throttle(() => void load(), 3000);
  $effect(() => {
    const e = live.lastEvent;
    if (e && /^(work\.stage_changed|release\.)/.test(e.type)) later();
  });
  const titleOf = (id: string) => live.cards().find((c) => c.id === id)?.title ?? flow?.cycle.find((c) => c.id === id)?.title ?? '';
  function open(title: string, ids: string[]) {
    list = { title, rows: ids.map((id) => ({ id, title: titleOf(id) })) };
  }
  const labels = $derived(flow?.weeks.map((w) => shortDay(w.start)) ?? []);
  const pctText = (v: number | null) => (v == null ? '–' : `${Math.round(v * 100)}%`);
  const STAGES = ['building', 'in_pr', 'merged', 'on_qa', 'qa_verified'] as const;
  type Cost = FlowView['cost'][number];
</script>

{#snippet costId(c: Cost)}<IdRef id={c.id} title={c.title} />{/snippet}

{#if failed && !flow}
  <p class="muted">Couldn't read the flow. <button class="btn small" onclick={load}>Retry</button></p>
{:else if flow}
  <section class="flow" aria-label="Flow" data-flow>
    <ul class="kpis" aria-label="Delivery">
      <li><span class="n">{flow.dora.deploys_per_week.toFixed(1)}</span><span class="l">releases a week</span></li>
      <li><span class="n">{flow.dora.lead_time_hours == null ? '–' : flow.dora.lead_time_hours < 1 ? '<1 h' : duration(flow.dora.lead_time_hours)}</span><span class="l">merge to prod, median</span></li>
      <li><span class="n">{flow.cycle_p85_hours == null ? '–' : duration(flow.cycle_p85_hours)}</span><span class="l">cycle time, 85% within</span></li>
      <li><span class="n">{pctText(flow.dora.change_failure_rate)}</span><span class="l">releases followed by a revert</span></li>
      <li><span class="n">{pctText(flow.dora.rework_rate)}</span><span class="l">merged PRs that are reverts</span></li>
      <li class="fc" data-forecast>
        <span class="n">{flow.forecast.p85_date ? shortDay(flow.forecast.p85_date) : '–'}</span>
        <span class="l">{flow.forecast.remaining} open items on now done by then (85% likely){flow.forecast.p50_date ? `; 50% by ${shortDay(flow.forecast.p50_date)}` : ''}</span>
      </li>
    </ul>
    {#if flow.forecast.mix_shift}<p class="warn" role="status">{flow.forecast.mix_shift}</p>{/if}
    <div class="grid">
      <Columns
        title="Weekly throughput"
        note="items per week; click a week for its items"
        {labels}
        series={[
          { key: 'merged', label: 'Merged', values: flow.weeks.map((w) => w.merged.length) },
          { key: 'verified', label: 'QA verified', values: flow.weeks.map((w) => w.verified.length) },
          { key: 'prod', label: 'In prod', values: flow.weeks.map((w) => w.prod.length) },
        ]}
        onpick={(i) => {
          const w = flow!.weeks[i];
          open(`Week of ${shortDay(w.start)}: merged, verified, in prod`, [...new Set([...w.merged, ...w.verified, ...w.prod])]);
        }}
      />
      <Scatter title="Cycle time" note="first build to prod, per item" points={flow.cycle.map((c) => ({ id: c.id, label: c.title, at: c.at, hours: c.hours }))} onpick={(id) => ui.openPeek(id)} />
      <Strip
        title="Aging work"
        note="open items by stage, age since first build"
        p50={flow.cycle_p50_hours}
        p85={flow.cycle_p85_hours}
        rows={STAGES.map((s) => ({
          key: s,
          label: STAGE_LABEL[s],
          items: flow!.aging.filter((a) => a.stage === s).map((a) => ({ id: a.id, label: a.title, hours: a.hours })),
        })).filter((r) => r.items.length > 0)}
        onpick={(id) => ui.openPeek(id)}
      />
      <div class="cost">
        <h3>Cost per item <span class="muted">tokens over its runs, failed attempts apart</span></h3>
        <DataTable
          label="Cost per item"
          noun="items"
          rows={flow.cost}
          rowKey={(c) => c.id}
          filter={false}
          maxHeight="260px"
          sort={{ key: 'tokens', desc: true }}
          columns={[
            { key: 'id', label: 'Item', value: (c) => c.id, text: (c) => `${c.id} ${c.title}`, cell: costId },
            { key: 'tokens', label: 'Tokens', value: (c) => c.tokens, text: (c) => compact(c.tokens), align: 'right', fit: true },
            { key: 'failed', label: 'Failed', value: (c) => c.failed_tokens, text: (c) => compact(c.failed_tokens), align: 'right', fit: true },
            { key: 'runs', label: 'Runs', value: (c) => c.runs, text: (c) => (c.failed_runs ? `${c.runs} (${c.failed_runs}✕)` : `${c.runs}`), align: 'right', fit: true },
          ] satisfies Column<Cost>[]}
          empty="No runs with tokens in this window."
        />
      </div>
    </div>
  </section>
{/if}
{#if list}<ListPanel title={list.title} rows={list.rows} onclose={() => (list = null)} />{/if}

<style>
  .flow {
    display: grid;
    gap: var(--s4);
  }
  .kpis {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
    gap: 1px;
    margin: 0;
    padding: 0;
    list-style: none;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--line);
    overflow: hidden;
  }
  .kpis li {
    align-content: start;
    display: grid;
    gap: 2px;
    padding: var(--s2) var(--s3);
    background: var(--surface);
  }
  .n {
    font-size: var(--text-lg);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    color: var(--text);
  }
  .l {
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .warn {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--warning-ink);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(420px, 1fr));
    gap: var(--s5) var(--s6);
  }
  h3 {
    margin: 0 0 var(--s2);
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .muted {
    color: var(--text-2);
    font-weight: 400;
  }
  @media (max-width: 720px) {
    .grid {
      grid-template-columns: 1fr;
    }
  }
</style>
