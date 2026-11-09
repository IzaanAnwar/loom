<script lang="ts">
  import { api } from '../../lib/api';
  import { tokens } from '../../lib/format';
  import type { Insights, InsightStat as Stat, InsightTokens, SearchLogStats } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import { duration } from '../kpi/format';
  import Kpi from '../kpi/Kpi.svelte';
  import WeekBars from './WeekBars.svelte';
  import RankBars from './RankBars.svelte';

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
  const weeks = (pick: (w: Insights['weeks'][number]) => number) => (data?.weeks ?? []).map((w) => ({ start: w.start, value: pick(w) }));
  /** Cache reads dwarf the rest (every request rereads the context), so each count is its own series. */
  const MEASURES: { key: string; label: string; pick: (t: InsightTokens) => number }[] = [
    { key: 'all', label: 'All', pick: (t) => t.tokens_in + t.tokens_out + t.cache_read + t.cache_write },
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
  const success = $derived.by(() => {
    const out = data?.agents.outcomes ?? [];
    const total = out.reduce((n, o) => n + o.n, 0);
    const ok = out.find((o) => o.outcome === 'completed')?.n ?? 0;
    return total ? Math.round((100 * ok) / total) : null;
  });
</script>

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
      <div class="tiles">{#each [0, 1, 2, 3] as i (i)}<span class="skeleton" style:height="76px"></span>{/each}</div>
    {:else}
      <section class="tiles" aria-label="Lead times">
        {#each LEAD as l (l.key)}
          {@const s = data.lead[l.key]}
          <div class="tile" title={l.hint}>
            <span class="tl">{l.label}</span>
            <span class="tv">{stat(s)}</span>
            <span class="ts">median · {p90(s)}{p90(s) ? ' · ' : ''}n={s.n}</span>
          </div>
        {/each}
      </section>

      <div class="grid">
        <section class="card">
          <h2>Throughput <span class="faint">items to QA done, per week</span></h2>
          <WeekBars weeks={weeks((w) => w.done)} label="Items done per week" />
        </section>
        <section class="card">
          <h2>Merged PRs <span class="faint">per week, promotions left out</span></h2>
          <WeekBars weeks={weeks((w) => w.merged_prs)} label="Merged PRs per week" />
        </section>
        <section class="card">
          <h2>Releases <span class="faint">items first shipped to prod, per week</span></h2>
          <WeekBars weeks={weeks((w) => w.released)} label="Items released per week" />
        </section>
        <section class="card">
          <div class="head">
            <h2>Tokens <span class="faint">{measure.key === 'all' ? 'every count' : measure.label.toLowerCase()}, per week</span></h2>
            <div class="seg small" role="group" aria-label="Token count">
              {#each MEASURES as m (m.key)}
                <button class:on={measureKey === m.key} aria-pressed={measureKey === m.key} onclick={() => (measureKey = m.key)}>{m.label}</button>
              {/each}
            </div>
          </div>
          <WeekBars weeks={weeks(measure.pick)} label="{measure.label} tokens per week" format={tokens} />
          <p class="totals">{span}: {windowTotals.map((t) => `${t.label.toLowerCase()} ${tokens(t.value)}`).join(' · ')}</p>
        </section>
        {#if searchStats}
          <section class="card" aria-label="Search">
            <div class="head">
              <h2>Search <span class="faint">your board searches, last 30 days</span></h2>
              {#if searchStats.searches}<button class="btn ghost small" onclick={clearSearchLog}>Clear</button>{/if}
            </div>
            <div class="minis">
              <div><span class="mv">{rate(searchStats.zero_results, searchStats.searches)}</span><span class="ml">found nothing</span></div>
              <div><span class="mv">{rate(searchStats.rephrased, searchStats.searches)}</span><span class="ml">asked again</span></div>
              <div><span class="mv">{rate(searchStats.clicks_below_3, searchStats.clicks)}</span><span class="ml">clicked below #3</span></div>
            </div>
            <p class="totals">{searchStats.searches} searches · {searchStats.clicks} opened a result</p>
          </section>
        {/if}
        <section class="card">
          <h2>Agent runs <span class="faint">{success === null ? '' : `${success}% completed`}</span></h2>
          <RankBars rows={data.agents.outcomes.map((o) => ({ key: o.outcome, value: o.n }))} empty="No agent runs in this window" />
        </section>
        <section class="card">
          <h2>Why runs stopped <span class="faint">failed, lost, stalled</span></h2>
          <RankBars rows={data.agents.failures.map((f) => ({ key: f.reason, value: f.n }))} empty="No failures in this window" />
        </section>
        <section class="card">
          <h2>Models <span class="faint">{measure.key === 'all' ? 'tokens' : measure.label.toLowerCase()} by model</span></h2>
          <RankBars
            rows={data.models.filter((m) => measure.pick(m) > 0).map((m) => ({ key: m.model, value: measure.pick(m), note: `${m.runs} runs` }))}
            format={tokens}
            empty="No token use recorded"
          />
        </section>
        <section class="card">
          <h2>Most tokens <span class="faint">{measure.key === 'all' ? '' : `${measure.label.toLowerCase()} `}by item</span></h2>
          <RankBars
            rows={data.items.filter((i) => measure.pick(i) > 0).sort((a, b) => measure.pick(b) - measure.pick(a)).map((i) => ({ key: `${i.work_id} ${i.title}`, value: measure.pick(i), note: `${i.runs} runs` }))}
            format={tokens}
            empty="No token use recorded"
          />
        </section>
      </div>

      <section class="card releases">
        <h2>Releases shipped</h2>
        {#if data.releases.length}
          <table>
            <thead><tr><th>Release</th><th>When</th><th>Tags</th><th class="n">Items</th></tr></thead>
            <tbody>
              {#each data.releases as r (r.id)}
                <tr>
                  <td>{r.id}</td>
                  <td>{new Date(r.recorded_at).toLocaleDateString([], { day: 'numeric', month: 'short' })}</td>
                  <td class="tags">{Object.entries(r.tags).map(([k, v]) => `${k} ${v}`).join(' · ')}</td>
                  <td class="n">{r.work}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        {:else}
          <p class="faint">No release recorded in this window.</p>
        {/if}
      </section>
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
    gap: var(--s4);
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
  .seg.small button {
    height: 18px;
    padding: 0 6px;
    font-size: var(--text-xs);
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--s2);
  }
  .totals {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: var(--s3);
  }
  .tile {
    display: grid;
    gap: 2px;
    padding: var(--s3) var(--s4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .tl {
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .tv {
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.02em;
    font-variant-numeric: tabular-nums;
  }
  .ts {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .minis {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--s3);
  }
  .minis div {
    display: grid;
    align-content: start;
    gap: 2px;
  }
  .mv {
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.02em;
    font-variant-numeric: tabular-nums;
  }
  .ml {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
    gap: var(--s3);
  }
  .card {
    display: grid;
    align-content: start;
    gap: var(--s3);
    padding: var(--s3) var(--s4) var(--s4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  h2 .faint {
    font-weight: 450;
    font-size: var(--text-sm);
    margin-left: 4px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th {
    text-align: left;
    color: var(--text-3);
    font-weight: 500;
  }
  th,
  td {
    padding: 6px 4px;
    border-bottom: 1px solid var(--line);
  }
  .n {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .tags {
    color: var(--text-2);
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
  }
</style>
