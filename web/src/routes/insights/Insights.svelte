<script lang="ts">
  import { api } from '../../lib/api';
  import type { Insights, InsightStat as Stat, InsightTokens, SearchLogStats } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import { duration } from '../kpi/format';
  import Kpi from '../kpi/Kpi.svelte';
  import RankBars from './RankBars.svelte';
  import Columns from '../../lib/charts/Columns.svelte';
  import { compact, shortDay } from '../../lib/charts/scale';
  import DataTable from '../../lib/table/DataTable.svelte';
  import type { Column } from '../../lib/table/column';
  import IdRef from '../../lib/IdRef.svelte';

  /** How the work flows, for whoever leads it: throughput, lead times, review and QA waits, agents and tokens.
   *  Never per person (FRAMING): every number is the team's or the system's. */
  const WINDOWS = ['30d', '90d', '180d'];
  let span = $state('90d');
  let data = $state<Insights | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const w = span;
    let current = true;
    error = null;
    api
      .insights(w)
      .then((d) => current && (data = d))
      .catch((e: Error) => current && (error = e.message));
    return () => {
      current = false;
    };
  });

  /** The owner's board searches, last 30 days (queries only, kept 30 days). */
  let searchStats = $state<SearchLogStats | null>(null);
  $effect(() => {
    api.searchStats().then((s) => (searchStats = s), () => (searchStats = null));
  });
  const rate = (n: number, of: number) => (of ? `${Math.round((100 * n) / of)}%` : '–');
  async function clearSearchLog() {
    await api.searchLogClear().catch(() => {});
    searchStats = await api.searchStats().catch(() => null);
  }

  const stat = (s: Stat) => (s.median_s === null ? '–' : duration(s.median_s));
  const p90 = (s: Stat) => (s.p90_s === null ? '' : `p90 ${duration(s.p90_s)}`);
  const LEAD: { key: keyof Insights['lead']; label: string; hint: string }[] = [
    { key: 'idea_to_prod', label: 'Idea to prod', hint: 'created to a recorded prod release' },
    { key: 'idea_to_done', label: 'Idea to QA done', hint: 'created to QA done, for items that went through work (board clean-ups left out)' },
    { key: 'review_wait', label: 'Review wait', hint: 'PR ready to first review' },
    { key: 'qa_to_prod', label: 'QA to prod', hint: 'QA verified to released' },
  ];
  const labels = $derived((data?.weeks ?? []).map((w) => shortDay(w.start)));
  const series = (pick: (w: Insights['weeks'][number]) => number) => (data?.weeks ?? []).map(pick);
  /** Cache reads dwarf the rest (every request rereads the context), so each count is its own series. */
  const MEASURES: { key: string; label: string; pick: (t: InsightTokens) => number }[] = [
    { key: 'all', label: 'All types', pick: (t) => t.tokens_in + t.tokens_out + t.cache_read + t.cache_write },
    { key: 'in', label: 'Input', pick: (t) => t.tokens_in },
    { key: 'out', label: 'Output', pick: (t) => t.tokens_out },
    { key: 'write', label: 'Cache write', pick: (t) => t.cache_write },
    { key: 'read', label: 'Cache read', pick: (t) => t.cache_read },
  ];
  let measureKey = $state('all');
  const measure = $derived(MEASURES.find((m) => m.key === measureKey) ?? MEASURES[0]);
  const windowTotals = $derived(
    MEASURES.slice(1).map((m) => ({ label: m.label, value: (data?.weeks ?? []).reduce((n, w) => n + m.pick(w), 0) })),
  );
  type Model = Insights['models'][number];
  type Item = Insights['items'][number];
  type Release = Insights['releases'][number];
  const models = $derived((data?.models ?? []).filter((m) => measure.pick(m) > 0));
  const items = $derived((data?.items ?? []).filter((i) => measure.pick(i) > 0));
  const stopped = $derived((data?.agents.failures ?? []).reduce((n, f) => n + f.n, 0));
  const human = (k: string) => k.replaceAll('_', ' ');
  const shortDate = (t: string) => new Date(t).toLocaleDateString([], { day: 'numeric', month: 'short' });
  const success = $derived.by(() => {
    const out = data?.agents.outcomes ?? [];
    const total = out.reduce((n, o) => n + o.n, 0);
    const ok = out.find((o) => o.outcome === 'completed')?.n ?? 0;
    return total ? Math.round((100 * ok) / total) : null;
  });
</script>

{#snippet itemId(i: Item)}<IdRef id={i.work_id} title={i.title} />{/snippet}

<main class="page" data-page="insights">
  <PageHeader title="Insights" icon="insights" sub="the team's flow, never per person">
    <div class="seg" role="group" aria-label="Window">
      {#each WINDOWS as w (w)}
        <button class:on={span === w} aria-pressed={span === w} onclick={() => (span = w)}>{w}</button>
      {/each}
    </div>
  </PageHeader>

  <div class="body">
    {#if error}
      <p class="note" role="status">Insights couldn't load: {error}</p>
    {:else if !data}
      <span class="skeleton" style:height="64px"></span>
    {:else}
      <ul class="kpis" aria-label="Lead times">
        {#each LEAD as l (l.key)}
          {@const s = data.lead[l.key]}
          <li title={l.hint}>
            <span class="n">{stat(s)}</span>
            <span class="l">{l.label}, median</span>
            <span class="s">{p90(s)}{p90(s) ? ' · ' : ''}n={s.n}</span>
          </li>
        {/each}
      </ul>

      <div class="two">
        <Columns
          title="Flow per week"
          note="per week: QA done, PRs merged, released"
          {labels}
          series={[
            { key: 'done', label: 'QA done', values: series((w) => w.done) },
            { key: 'merged', label: 'PRs merged', values: series((w) => w.merged_prs) },
            { key: 'released', label: 'Released', values: series((w) => w.released) },
          ]}
        />
        <div class="tokens">
          <Columns
            title="Tokens per week"
            note={measure.key === 'all' ? 'all token types' : measure.label.toLowerCase()}
            {labels}
            series={[{ key: measure.key, label: measure.label, values: series(measure.pick) }]}
          >
            {#snippet actions()}
              <div class="switch">
                <div class="seg small" role="group" aria-label="Token type">
                  {#each MEASURES as m (m.key)}
                    <button class:on={measureKey === m.key} aria-pressed={measureKey === m.key} onclick={() => (measureKey = m.key)}>{m.label}</button>
                  {/each}
                </div>
              </div>
            {/snippet}
          </Columns>
          <p class="totals">{span}: {windowTotals.map((t) => `${t.label.toLowerCase()} ${compact(t.value)}`).join(' · ')}</p>
        </div>
      </div>

      <div class="two">
        <section class="block" aria-labelledby="runs-h">
          <header><h2 id="runs-h">Agent runs</h2><span class="muted">{success === null ? 'how runs ended' : `${success}% completed`}</span></header>
          <RankBars rows={data.agents.outcomes.map((o) => ({ key: human(o.outcome), value: o.n }))} empty="No agent runs in this window" />
        </section>
        <section class="block" aria-labelledby="stops-h">
          <header><h2 id="stops-h">Why runs stopped</h2><span class="muted">reasons for the {stopped} runs that failed, were lost or stalled</span></header>
          <RankBars rows={data.agents.failures.map((f) => ({ key: f.reason === 'failed' ? 'error exit' : human(f.reason), value: f.n }))} empty="No failures in this window" />
        </section>
      </div>

      <div class="two">
        <section class="block" aria-labelledby="items-h">
          <header><h2 id="items-h">Tokens by item</h2><span class="muted">{measure.key === 'all' ? 'all token types' : measure.label.toLowerCase()}, over the item's runs</span></header>
          <DataTable
            label="Tokens by item"
            noun="items"
            rows={items}
            rowKey={(i) => i.work_id}
            filter={items.length > 8}
            maxHeight="320px"
            sort={{ key: 'tokens', desc: true }}
            columns={[
              { key: 'id', label: 'Item', value: (i) => i.work_id, text: (i) => `${i.work_id} ${i.title}`, cell: itemId },
              { key: 'tokens', label: 'Tokens', value: (i) => measure.pick(i), text: (i) => compact(measure.pick(i)), align: 'right', fit: true },
              { key: 'runs', label: 'Runs', value: (i) => i.runs, align: 'right', fit: true },
            ] satisfies Column<Item>[]}
            empty="No token use recorded."
          />
        </section>
        <section class="block" aria-labelledby="models-h">
          <header><h2 id="models-h">Tokens by model</h2><span class="muted">{measure.key === 'all' ? 'all token types' : measure.label.toLowerCase()}</span></header>
          <DataTable
            label="Tokens by model"
            noun="models"
            rows={models}
            rowKey={(m) => m.model}
            filter={false}
            sort={{ key: 'tokens', desc: true }}
            columns={[
              { key: 'model', label: 'Model', value: (m) => m.model },
              { key: 'tokens', label: 'Tokens', value: (m) => measure.pick(m), text: (m) => compact(measure.pick(m)), align: 'right', fit: true },
              { key: 'runs', label: 'Runs', value: (m) => m.runs, align: 'right', fit: true },
            ] satisfies Column<Model>[]}
            empty="No token use recorded."
          />
        </section>
      </div>

      <section class="block" aria-labelledby="rel-h">
        <header><h2 id="rel-h">Releases shipped</h2><span class="muted">{data.releases.length} in {span}</span></header>
        <DataTable
          label="Releases shipped"
          noun="releases"
          rows={data.releases}
          rowKey={(r) => r.id}
          filter={data.releases.length > 8}
          maxHeight="320px"
          sort={{ key: 'when', desc: true }}
          columns={[
            { key: 'id', label: 'Release', value: (r) => r.id, fit: true },
            { key: 'when', label: 'When', value: (r) => r.recorded_at, text: (r) => shortDate(r.recorded_at), fit: true },
            { key: 'tags', label: 'Tags', value: (r) => Object.entries(r.tags).map(([k, v]) => `${k} ${v}`).join(' · ') },
            { key: 'work', label: 'Items', value: (r) => r.work, align: 'right', fit: true },
          ] satisfies Column<Release>[]}
          empty="No release recorded in this window."
        />
      </section>

      {#if searchStats}
        <section class="block" aria-labelledby="search-h">
          <header>
            <h2 id="search-h">Search</h2>
            <span class="muted">your board searches, last 30 days{searchStats.searches ? `: ${searchStats.searches} searches, ${searchStats.clicks} opened a result` : ''}</span>
            {#if searchStats.searches}<button class="btn ghost small" onclick={clearSearchLog}>Clear</button>{/if}
          </header>
          {#if !searchStats.searches}
            <p class="muted empty">No searches in the last 30 days. Once people search, this shows how often a search found nothing, was repeated, or was opened past the third result.</p>
          {:else}
          <ul class="kpis" aria-label="Search">
            <li><span class="n">{rate(searchStats.zero_results, searchStats.searches)}</span><span class="l">found nothing</span></li>
            <li><span class="n">{rate(searchStats.rephrased, searchStats.searches)}</span><span class="l">asked again</span></li>
            <li><span class="n">{rate(searchStats.clicks_below_3, searchStats.clicks)}</span><span class="l">clicked below #3</span></li>
          </ul>
          {/if}
        </section>
      {/if}
    {/if}

    <details class="all">
      <summary>Every measure</summary>
      <Kpi />
    </details>
  </div>
</main>

<style>
  .body {
    display: grid;
    gap: var(--s8);
    max-width: 1200px;
    padding: var(--s4) var(--s6) var(--s8);
  }
  .seg {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-sunken);
  }
  .seg button {
    all: unset;
    height: 22px;
    padding: 0 8px;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .seg button.on {
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--line);
  }
  .seg button:focus-visible {
    outline: 2px solid var(--accent);
  }
  .tokens {
    display: grid;
    gap: var(--s2);
    min-width: 0;
  }
  /* In the legend's place under the caption, so both top charts start their plots at the same height. */
  .switch {
    order: 2;
    flex-basis: 100%;
  }
  .seg.small button {
    height: 18px;
    padding: 0 6px;
    font-size: var(--text-xs);
  }
  .kpis {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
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
    display: grid;
    align-content: start;
    gap: 2px;
    padding: var(--s2) var(--s3);
    background: var(--surface);
  }
  .n {
    font-size: var(--text-lg);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .l {
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .s {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .two {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(340px, 1fr));
    gap: var(--s5);
    align-items: start;
  }
  .block {
    display: grid;
    gap: var(--s2);
    min-width: 0;
  }
  .block > header {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    flex-wrap: wrap;
    padding-bottom: var(--s2);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .muted {
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .empty {
    margin: 0;
    padding-top: var(--s3);
  }
  .totals {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .note {
    margin: 0;
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    background: var(--surface-sunken);
    color: var(--text-2);
  }
  .all summary {
    cursor: pointer;
    color: var(--text-2);
    font-weight: 500;
    padding: var(--s2) 0;
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .two {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  @media (max-width: 600px) {
    .seg button,
    .seg.small button {
      height: 32px;
      padding: 0 10px;
    }
  }
</style>
