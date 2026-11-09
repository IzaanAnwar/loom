<script lang="ts">
  import type { Kpi, KpiBy, KpiClass, KpiReport } from './types';
  import { statWord, value, weekLabel } from './format';
  import GroupBars from './GroupBars.svelte';
  import WeekColumns from './WeekColumns.svelte';

  const WINDOWS = ['7d', '30d', '90d'];
  const GROUPS: { by: KpiBy | ''; label: string }[] = [
    { by: '', label: 'No grouping' },
    { by: 'repo', label: 'Repo' },
    { by: 'area', label: 'Area' },
    { by: 'agent_type', label: 'Agent type' },
    { by: 'week', label: 'Week' },
  ];
  const CLASSES: { id: KpiClass; title: string }[] = [
    { id: 'delivery', title: 'Delivery' },
    { id: 'quality', title: 'Quality' },
    { id: 'agent', title: 'Agent effectiveness' },
    { id: 'human_load', title: 'Human load' },
    { id: 'economics', title: 'Economics' },
  ];

  let span = $state('30d');
  let by = $state<KpiBy | ''>('');
  let report = $state<KpiReport | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const q = `window=${encodeURIComponent(span)}${by ? `&by=${by}` : ''}`;
    let live = true;
    error = null;
    fetch(`/api/kpi?${q}`)
      .then(async (res) => {
        const body = await res.json();
        if (!res.ok) throw new Error(body?.error?.message ?? `${res.status}`);
        if (live) report = body as KpiReport;
      })
      .catch((e: Error) => {
        if (live) error = e.message;
      });
    return () => {
      live = false;
    };
  });

  const since = $derived(
    report ? new Date(report.since).toLocaleDateString([], { day: 'numeric', month: 'short' }) : '',
  );
  const context = (k: Kpi) =>
    [statWord(k.stat), k.total.p90 !== null ? `p90 ${value(k.total.p90, k.unit)}` : '', `n=${k.total.n}`]
      .filter(Boolean)
      .join(' · ');
</script>

<div class="kpi">
  <header>
    <h2>KPIs</h2>
    <p class="muted">
      How work contracts move from intent to evidence: lead and cycle time, rework, first-pass acceptance of agent runs,
      and the load on you (decisions waiting, gates open).
      {#if report}
        Last {report.window}, since {since}; {report.releases}
        {report.releases === 1 ? 'release' : 'releases'} recorded.
      {/if}
    </p>
  </header>

  <div class="toolbar">
    <div class="segments" role="radiogroup" aria-label="Window">
      {#each WINDOWS as w (w)}
        <button role="radio" aria-checked={span === w} class:on={span === w} onclick={() => (span = w)}>{w}</button>
      {/each}
    </div>
    <label class="field group">
      <span class="sr-only">Group by</span>
      <select bind:value={by}>
        {#each GROUPS as g (g.by)}
          <option value={g.by}>{g.label}</option>
        {/each}
      </select>
    </label>
    <p class="why">Grouped by repo, area, agent type or week only. These measure the system, never a person.</p>
  </div>

  {#if error}
    <p class="error" role="alert">Couldn't load the KPIs: {error}</p>
  {:else if !report}
    <p class="muted">Loading</p>
  {:else}
    {#each CLASSES as c (c.id)}
      {@const kpis = report.kpis.filter((k) => k.class === c.id)}
      {#if kpis.length}
        <section aria-labelledby={`kpi-${c.id}`}>
          <h2 id={`kpi-${c.id}`}>{c.title}</h2>
          <ul class="rows">
            {#each kpis as k (k.id)}
              <li class:hidden={!k.shown}>
                <div class="head">
                  <div>
                    <div class="label">{k.label}</div>
                    <div class="context">{k.shown ? context(k) : k.reason}</div>
                  </div>
                  <div class="num">{k.shown ? value(k.total.value, k.unit) : 'Later'}</div>
                </div>
                {#if k.shown && k.groups.length > 1}
                  {#if report.by === 'week'}
                    <WeekColumns groups={k.groups} unit={k.unit} label={k.label} />
                  {:else}
                    <GroupBars groups={k.groups} unit={k.unit} label={k.label} />
                  {/if}
                {:else if k.shown && k.groups.length === 1}
                  <div class="context">
                    All in {report.by === 'week' ? weekLabel(k.groups[0].key) : k.groups[0].key}
                  </div>
                {/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}
    {/each}
  {/if}
</div>

<style>
  .kpi {
    max-width: 760px;
    padding: 24px 24px 48px;
  }
  h2 {
    margin: 0 0 4px;
    font-size: 20px;
  }
  header p {
    margin: 0;
    font-size: var(--text-md);
  }
  @media (max-width: 520px) {
    .kpi {
      padding: 16px 16px 40px;
    }
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    margin: 16px 0 20px;
  }
  .segments {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius-pill);
    background: var(--card);
  }
  .segments button {
    border: 0;
    background: transparent;
    padding: 4px 12px;
    border-radius: var(--radius-pill);
    color: var(--muted);
    font-weight: 600;
    cursor: pointer;
    min-height: 28px;
  }
  .segments button:hover {
    background: var(--hover);
  }
  .segments button.on {
    background: var(--soft);
    color: var(--soft-ink);
  }
  .segments button:focus-visible,
  select:focus-visible {
    outline: 2px solid var(--brand);
    outline-offset: 2px;
  }
  .group select {
    min-height: 32px;
    padding: 4px 10px;
    border: 1px solid var(--control-border);
    border-radius: var(--radius);
    background: var(--control-bg);
    color: var(--fg);
  }
  .why {
    flex-basis: 100%;
    margin: 0;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  section {
    border: 1px solid var(--border);
    border-radius: 16px;
    background: var(--card);
    padding: 4px 16px;
    margin-bottom: 16px;
  }
  h2 {
    font-size: 15px;
    font-weight: 600;
    margin: 12px 0 4px;
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .rows li {
    padding: 10px 0;
    border-top: 1px solid var(--divider);
  }
  .rows li:first-child {
    border-top: 0;
  }
  .head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 12px;
  }
  .label {
    font-weight: 600;
  }
  .context {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .num {
    font: 550 15px/1.3 var(--mono);
    white-space: nowrap;
  }
  .hidden .label,
  .hidden .num {
    color: var(--muted);
  }
  .hidden .num {
    font: 600 12px/1.3 var(--font);
  }
  .error {
    color: var(--critical-ink);
  }
</style>
