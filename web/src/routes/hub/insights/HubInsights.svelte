<script lang="ts">
  import type { HubInsights, PersonSeries } from '../../../lib/hub-types';
  import PageHeader from '../../../shell/PageHeader.svelte';
  import { hub } from '../hub.svelte';
  import Columns from '../../../lib/charts/Columns.svelte';
  import Lines from '../../../lib/charts/Lines.svelte';
  import { SERIES, compact, shortDay } from '../../../lib/charts/scale';
  import { duration } from '../../kpi/format';

  /** LOOM-640: the team's progress to prod, what waits on people, stability next to throughput, rework and cost, by
   *  week, from the facts laptops send. People are always alphabetical and never ranked; no story points, velocity
   *  or lines of code. Fetches `/hub/api/charts` itself. */
  const WINDOWS = [8, 12, 26];
  let weeks = $state(12);
  let data = $state<HubInsights | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const w = weeks;
    let current = true;
    error = null;
    fetch(`/hub/api/charts?weeks=${w}`, { credentials: 'same-origin' })
      .then(async (r) => {
        if (!r.ok) throw new Error(((await r.json().catch(() => ({}))) as { error?: { message?: string } }).error?.message ?? r.statusText);
        return (await r.json()) as HubInsights;
      })
      .then((d) => current && (data = d))
      .catch((e: Error) => current && (error = e.message));
    return () => {
      current = false;
    };
  });

  const labels = $derived((data?.weeks ?? []).map((w) => shortDay(w)));
  const sum = (rows: PersonSeries[]) => labels.map((_, i) => rows.reduce((n, r) => n + (r.values[i] ?? 0), 0));
  /** Stacked by person while each person has a colour of their own; past that, the team's total (the table under
   *  the charts has every person). */
  const byPerson = (rows: PersonSeries[], team: string) =>
    rows.length > 0 && rows.length <= SERIES.length
      ? rows.map((r) => ({ key: r.person, label: hub.name(r.person), values: r.values }))
      : [{ key: 'team', label: team, values: sum(rows) }];
  const usd = (n: number) => `$${n.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
  const total = (v: number[]) => v.reduce((n, x) => n + x, 0);
  const people = $derived((data?.cost.tokens_by_person ?? []).map((t, i) => ({
    person: t.person,
    tokens: total(t.values),
    week: t.values[t.values.length - 1] ?? 0,
    cost: total(data?.cost.cost_usd_by_person[i]?.values ?? []),
  })));
</script>

<main class="page" data-page="hub-insights">
  <PageHeader title="Insights" icon="insights" sub="the team's progress, waits, stability and cost">
    <div class="seg" role="group" aria-label="Weeks">
      {#each WINDOWS as w (w)}
        <button class:on={weeks === w} aria-pressed={weeks === w} onclick={() => (weeks = w)}>{w} weeks</button>
      {/each}
    </div>
  </PageHeader>

  <div class="body">
    {#if error}
      <p class="note" role="status">Insights couldn't load: {error}</p>
    {:else if !data}
      <span class="skeleton" style:height="64px"></span>
    {:else}
      <section class="block" aria-labelledby="flow-h">
        <header><h2 id="flow-h">Progress to prod</h2><span class="muted">items reaching QA verified and prod, by the week they got there</span></header>
        <div class="two">
          <Columns title="Reached QA verified" note="items per week" {labels} stacked series={byPerson(data.flow.verified, 'Team')} />
          <Columns title="Reached prod" note="items per week" {labels} stacked series={byPerson(data.flow.shipped, 'Team')} />
        </div>
        <Lines
          title="Time from first build"
          note="median hours, items finishing that week"
          {labels}
          series={[
            { key: 'verified', label: 'to QA verified', values: data.flow.start_to_verified_h },
            { key: 'prod', label: 'to prod', values: data.flow.start_to_prod_h },
          ]}
        />
      </section>

      <section class="block" aria-labelledby="waits-h">
        <header><h2 id="waits-h">Waiting on people</h2><span class="muted">what agents and teammates wait on now, and how long agents waited</span></header>
        <div class="two">
          <table class="grid" aria-label="Queue per person">
            <thead><tr><th scope="col">Person</th><th scope="col" class="num">Questions</th><th scope="col" class="num">Reviews</th><th scope="col" class="num">Oldest</th></tr></thead>
            <tbody>
              {#each data.waits.queue as q (q.person)}
                <tr>
                  <th scope="row">{hub.name(q.person)}</th>
                  <td class="num">{q.decisions}</td>
                  <td class="num">{q.reviews}</td>
                  <td class="num">{q.oldest_secs === null ? '–' : duration(q.oldest_secs)}</td>
                </tr>
              {:else}
                <tr><td colspan="4" class="muted">Nobody on the hub yet.</td></tr>
              {/each}
            </tbody>
          </table>
          <Columns
            title="Hours agents waited on answers"
            note="asked to answered, by the week answered"
            {labels}
            stacked
            series={byPerson(data.waits.agent_wait_h_by_person, 'Team')}
          />
        </div>
      </section>

      <section class="block" aria-labelledby="stab-h">
        <header><h2 id="stab-h">Stability next to throughput</h2><span class="muted">what merged, and what went wrong after</span></header>
        <div class="two">
          <Columns title="Merged changes" note="per week" {labels} series={[{ key: 'merged', label: 'Merged', values: data.stability.merged }]} />
          <Columns
            title="After the merge"
            note="per week"
            {labels}
            stacked
            series={[
              { key: 'reverts', label: 'Reverts', values: data.stability.reverts },
              { key: 'escaped', label: 'Escaped mistakes', values: data.stability.mistakes_escaped },
              { key: 'red', label: 'Red after merge', values: data.stability.red_after_merge },
            ]}
          />
        </div>
        <Columns title="Flaky tests seen" note="per week" {labels} height={120} series={[{ key: 'flaky', label: 'Flaky tests', values: data.stability.flaky_tests }]} />
      </section>

      <section class="block" aria-labelledby="rework-h">
        <header><h2 id="rework-h">Rework</h2><span class="muted">review rounds, work that went back, and the owner's no with its reason</span></header>
        <div class="two">
          <Lines title="Review rounds per merged change" note="mean per week" {labels} series={[{ key: 'rounds', label: 'Review rounds', values: data.rework.review_rounds }]} />
          <Columns
            title="Went back"
            note="per week"
            {labels}
            series={[
              { key: 'reopened', label: 'Reopened', values: data.rework.reopened },
              { key: 'rejected', label: 'Owner said no', values: data.rework.rejected_rounds },
            ]}
          />
        </div>
        {#if data.rework.reasons.length}
          <ul class="reasons" aria-label="The owner's reasons">
            {#each data.rework.reasons as r (r.at + r.person + r.text)}
              <li><span class="when">{shortDay(r.at)}</span><span class="who">{hub.name(r.person)}{r.card ? ` · ${r.card}` : ''}</span><span>{r.text}</span></li>
            {/each}
          </ul>
        {:else}
          <p class="muted empty">No owner said no in this window.</p>
        {/if}
      </section>

      <section class="block" aria-labelledby="cost-h">
        <header><h2 id="cost-h">Cost</h2><span class="muted">estimated at list prices, per card and per merged change first</span></header>
        <div class="two">
          <table class="grid" aria-label="Cost per card">
            <thead><tr><th scope="col">Card</th><th scope="col" class="num">Cost</th><th scope="col" class="num">Merged</th><th scope="col" class="num">Per merge</th></tr></thead>
            <tbody>
              {#each data.cost.per_card as c (c.card)}
                <tr>
                  <th scope="row"><span class="id">{c.card}</span> {c.title}</th>
                  <td class="num">{usd(c.cost_usd)}</td>
                  <td class="num">{c.merged}</td>
                  <td class="num">{c.merged ? usd(c.cost_usd / c.merged) : '–'}</td>
                </tr>
              {:else}
                <tr><td colspan="4" class="muted">No agent work under a card in this window.</td></tr>
              {/each}
            </tbody>
          </table>
          <Lines
            title="Cost per merged change"
            note="US dollars, per week"
            {labels}
            series={[{ key: 'per', label: 'Per merged change', values: data.cost.per_merged_change_usd }]}
          />
        </div>
        <div class="two">
          <div class="sub">
            <h3>Tokens and cost per person</h3>
            <table class="grid" aria-label="Tokens and cost per person, alphabetical">
              <thead><tr><th scope="col">Person</th><th scope="col" class="num">This week</th><th scope="col" class="num">Tokens</th><th scope="col" class="num">Cost</th></tr></thead>
              <tbody>
                {#each people as p (p.person)}
                  <tr><th scope="row">{hub.name(p.person)}</th><td class="num">{compact(p.week)}</td><td class="num">{compact(p.tokens)}</td><td class="num">{usd(p.cost)}</td></tr>
                {/each}
              </tbody>
            </table>
            <p class="muted small">Alphabetical, over {weeks} weeks. Usage is a cost to plan for, not a measure of anyone's work.</p>
          </div>
          <Columns
            title="Tokens per week"
            note="every token type"
            {labels}
            stacked
            series={byPerson(data.cost.tokens_by_person, 'Team')}
          />
        </div>
        {#if data.cost.models.length}
          <table class="grid" aria-label="Cost per model">
            <thead><tr><th scope="col">Model</th><th scope="col" class="num">Tokens</th><th scope="col" class="num">Cost</th></tr></thead>
            <tbody>
              {#each data.cost.models as m (m.model)}
                <tr><th scope="row">{m.model}</th><td class="num">{compact(m.tokens)}</td><td class="num">{usd(m.cost_usd)}</td></tr>
              {/each}
            </tbody>
          </table>
        {/if}
      </section>
    {/if}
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
  .block {
    display: grid;
    gap: var(--s4);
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
  h3 {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .two {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(340px, 1fr));
    gap: var(--s5);
    align-items: start;
  }
  .sub {
    display: grid;
    gap: var(--s2);
    min-width: 0;
  }
  .grid {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  .grid th,
  .grid td {
    padding: var(--s1) var(--s2);
    border-bottom: 1px solid var(--line);
    text-align: left;
    font-weight: 400;
  }
  .grid thead th {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 500;
  }
  .grid .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .id {
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .reasons {
    display: grid;
    gap: var(--s1);
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
  }
  .reasons li {
    display: grid;
    grid-template-columns: 64px 160px minmax(0, 1fr);
    gap: var(--s2);
  }
  .when,
  .who {
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .muted {
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .small {
    margin: 0;
    font-size: var(--text-xs);
  }
  .empty {
    margin: 0;
  }
  .note {
    margin: 0;
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    background: var(--surface-sunken);
    color: var(--text-2);
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .two {
      grid-template-columns: minmax(0, 1fr);
    }
    .reasons li {
      grid-template-columns: minmax(0, 1fr);
      gap: 0;
    }
  }
  @media (max-width: 600px) {
    .seg button {
      height: 32px;
      padding: 0 10px;
    }
  }
</style>
