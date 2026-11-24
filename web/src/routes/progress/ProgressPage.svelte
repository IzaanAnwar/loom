<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { link, sessionPath, workPath } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import { STAGE_LABEL } from '../../lib/stages';
  import type { FlowProgress, ProgressWeek } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';

  /** The team's flow, week by week: what was merged, verified and shipped, how long work sits in each stage and
   *  where it waits now, each epic's throughput, and who and which sessions the flow came from. The system is
   *  measured: people are attribution inside the team's totals, in config order, never ranked. */
  onMount(() => {
    void live.start();
    void load();
  });

  let weeks = $state(8);
  let view = $state<FlowProgress | null>(null);
  let error = $state<string | null>(null);
  async function load() {
    try {
      view = await api.progress(weeks);
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  const later = throttle(() => void load(), 2000);
  $effect(() => {
    const e = live.lastEvent;
    if (e && /^(work\.stage_changed|pr\.merged|release\.|install\.|evidence\.added|commit\.seen|git\.push)/.test(e.type)) later();
  });

  type Metric = { key: keyof Omit<ProgressWeek, 'start'>; label: string; sub: string };
  const METRICS: Metric[] = [
    { key: 'merged', label: 'Merged', sub: 'PRs, promotions left out' },
    { key: 'verified', label: 'QA verified', sub: 'items, first time' },
    { key: 'shipped', label: 'Shipped to prod', sub: 'items, first time' },
    { key: 'releases', label: 'Releases', sub: 'recorded prod releases' },
    { key: 'started', label: 'Started', sub: 'items that began building' },
    { key: 'commits', label: 'Commits', sub: 'pushed' },
  ];
  const thisWeek = $derived(view?.weeks.at(-1));
  const lastWeek = $derived(view && view.weeks.length > 1 ? view.weeks.at(-2) : undefined);
  const weekLabel = (ts: string) => new Date(ts).toLocaleDateString([], { day: 'numeric', month: 'short', timeZone: 'UTC' });
  const WEEK_MS = 7 * 86_400_000;
  /** A week that ended before loom's record began: its numbers hold only what GitHub recorded, shown faint. */
  const unknown = (start: string) => !!view?.record_from && Date.parse(start) + WEEK_MS <= Date.parse(view.record_from);
  const delta = (m: Metric) => {
    if (!thisWeek || !lastWeek) return '';
    if (unknown(lastWeek.start)) return 'no record for last week';
    const d = thisWeek[m.key] - lastWeek[m.key];
    return d === 0 ? 'same as last week' : `${d > 0 ? '+' : '−'}${Math.abs(d)} vs last week`;
  };
  const max = (m: Metric) => Math.max(1, ...(view?.weeks ?? []).map((w) => w[m.key]));
  const hours = (h: number | null) => (h === null ? '–' : h < 1 ? `${Math.round(h * 60)}m` : h < 48 ? `${h.toFixed(1)}h` : `${(h / 24).toFixed(1)}d`);
  const sum = (v: number[]) => v.reduce((a, b) => a + b, 0);
  const rv = $derived(view?.review);
  const rvSum = (k: 'reviewed' | 'first_pass' | 'unreviewed' | 'escaped' | 'reverts' | 'decisions') => sum((rv?.weeks ?? []).map((w) => w[k]));
  const pct = (a: number, b: number) => (b ? `${Math.round((a / b) * 100)}%` : '–');
  const tokensText = (t: number | null) => (t === null ? '–' : t >= 1e6 ? `${(t / 1e6).toFixed(1)}M` : t >= 1000 ? `${Math.round(t / 1000)}k` : String(Math.round(t)));
  const teamTotal = (k: 'merged' | 'opened' | 'commits', i: number) => sum((view?.people ?? []).map((p) => p[k][i] ?? 0));
</script>

<main class="page" data-page="progress">
  <PageHeader title="Progress" icon="check" sub="the team's flow, week by week">
    <label class="weeks">
      <span class="sr-only">Weeks</span>
      <select bind:value={weeks} onchange={() => void load()}>
        {#each [4, 8, 12, 26] as n (n)}<option value={n}>Last {n} weeks</option>{/each}
      </select>
    </label>
  </PageHeader>

  {#if error}
    <p class="err" role="alert">Could not read progress: {error}</p>
  {:else if !view}
    <div class="body" aria-busy="true"><span class="skeleton"></span></div>
  {:else}
    <div class="body">
      <section class="block" aria-labelledby="week-h">
        <header><h2 id="week-h">This week</h2><span class="muted">week of {thisWeek ? weekLabel(thisWeek.start) : ''}, compared with the one before</span></header>
        <ul class="tiles">
          {#each METRICS as m (m.key)}
            <li class="tile">
              <span class="n">{thisWeek?.[m.key] ?? 0}</span>
              <span class="tl">{m.label}</span>
              <span class="ts">{delta(m) || m.sub}</span>
              <svg class="spark" viewBox="0 0 {view.weeks.length * 10} 24" preserveAspectRatio="none" role="img" aria-label="{m.label} per week: {view.weeks.map((w) => w[m.key]).join(', ')}">
                {#each view.weeks as w, i (w.start)}
                  {@const h = Math.max(w[m.key] ? 2 : 0, (w[m.key] / max(m)) * 22)}
                  <rect x={i * 10 + 1} y={24 - h} width="8" height={h} rx="1.5" class:now={i === view.weeks.length - 1}><title>{weekLabel(w.start)}: {w[m.key]}</title></rect>
                {/each}
              </svg>
            </li>
          {/each}
        </ul>
      </section>

      {#if rv}
        <section class="block" aria-labelledby="review-h" data-review-flow>
          <header>
            <h2 id="review-h">Review and owner time</h2>
            <span class="muted">from loom's review evidence, findings and decisions; escaped bugs and reverts are the guardrail</span>
          </header>
          <ul class="tiles">
            <li class="tile"><span class="n">{pct(rvSum('first_pass'), rvSum('reviewed'))}</span><span class="tl">Passed first review</span><span class="ts">{rvSum('reviewed')} of {rvSum('reviewed') + rvSum('unreviewed')} merged PRs have review evidence</span></li>
            <li class="tile"><span class="n">{rvSum('escaped')}</span><span class="tl">Escaped bugs</span><span class="ts">code defects found after merge</span></li>
            <li class="tile"><span class="n">{rvSum('reverts')}</span><span class="tl">Reverts</span><span class="ts">merged revert PRs</span></li>
            <li class="tile"><span class="n">{rvSum('decisions')}</span><span class="tl">Owner decisions</span><span class="ts">asked in these weeks</span></li>
          </ul>
          <div class="scroll">
            <table>
              <thead><tr><th scope="col">Week of</th><th scope="col" class="num">Reviewed</th><th scope="col" class="num">First pass</th><th scope="col" class="num">Rounds</th><th scope="col" class="num">Escaped</th><th scope="col" class="num">Reverts</th><th scope="col" class="num">Owner asks</th><th scope="col" class="num">Owner wait</th><th scope="col" class="num">Review tokens/PR</th></tr></thead>
              <tbody>
                {#each [...rv.weeks].reverse() as w (w.start)}
                  <tr class:unknown={unknown(w.start)}>
                    <th scope="row">{weekLabel(w.start)}</th>
                    <td class="num">{(unknown(w.start) ? '–' : w.reviewed)}</td>
                    <td class="num">{(unknown(w.start) ? '–' : pct(w.first_pass, w.reviewed))}</td>
                    <td class="num">{(unknown(w.start) ? '–' : w.rounds_median ?? '–')}</td>
                    <td class="num">{(unknown(w.start) ? '–' : w.escaped)}</td>
                    <td class="num">{(unknown(w.start) ? '–' : w.reverts)}</td>
                    <td class="num">{(unknown(w.start) ? '–' : w.decisions)}</td>
                    <td class="num">{(unknown(w.start) ? '–' : hours(w.wait_median_h))}</td>
                    <td class="num" title={w.tokens_prs ? `median of ${w.tokens_prs} PRs whose findings report tokens` : 'no review reported tokens'}>{(unknown(w.start) ? '–' : tokensText(w.tokens_median))}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
          {#if rv.owner.length}
            <h3 class="sub-h">Most owner time</h3>
            <ul class="sessions">
              {#each rv.owner as o (o.id)}
                <li><a class="mono" href={workPath(o.id)} onclick={link}>{o.id}</a> <span>{o.title}</span> <span class="muted">{o.decisions} decision{o.decisions === 1 ? '' : 's'} · waited {hours(o.wait_h)}{o.open ? ` · ${o.open} open` : ''}</span></li>
              {/each}
            </ul>
          {/if}
          <h3 class="sub-h">Reviewer evals</h3>
          {#if rv.evals.length}
            <ul class="sessions">
              {#each rv.evals as e (e.evidence_id)}
                <li><span>{e.reviewer}</span> <span class="muted">caught {e.escaped_caught} of {e.escaped} escaped bugs · flagged {e.clean_flagged} of {e.clean} clean PRs{e.tokens ? ` · ${tokensText(e.tokens)} tokens` : ''} · <a href={workPath(e.work_id)} onclick={link}>{e.work_id}</a></span></li>
              {/each}
            </ul>
          {:else}
            <p class="muted empty">No reviewer run reported yet. <code>loom review eval</code> gives the escaped-bug and clean-PR sets; <code>loom review score</code> records a run.</p>
          {/if}
        </section>
      {/if}

      <section class="block" aria-labelledby="weeks-h">
        <header>
          <h2 id="weeks-h">Week by week</h2>
          <span class="muted">Monday to Sunday, UTC{view.record_from ? `; loom's record starts ${new Date(view.record_from).toLocaleDateString([], { day: 'numeric', month: 'short' })}, so earlier weeks (faint) hold only what GitHub recorded` : ''}</span>
        </header>
        <div class="scroll">
          <table>
            <thead><tr><th scope="col">Week of</th>{#each METRICS as m (m.key)}<th scope="col" class="num">{m.label}</th>{/each}</tr></thead>
            <tbody>
              {#each [...view.weeks].reverse() as w (w.start)}
                <tr class:unknown={unknown(w.start)}><th scope="row">{weekLabel(w.start)}</th>{#each METRICS as m (m.key)}<td class="num">{w[m.key]}</td>{/each}</tr>
              {/each}
            </tbody>
          </table>
        </div>
      </section>

      <section class="block" aria-labelledby="stages-h">
        <header>
          <h2 id="stages-h">Time in each stage</h2>
          <span class="muted">from stage changes{view.stages_from ? ` since ${new Date(view.stages_from).toLocaleDateString()}` : ''}; waiting now from each item's stage time</span>
        </header>
        <div class="scroll">
          <table>
            <thead>
              <tr><th scope="col">Stage</th><th scope="col" class="num">Median</th><th scope="col" class="num">p90</th><th scope="col" class="num">Left it</th><th scope="col" class="num">Waiting now</th><th scope="col">Oldest</th></tr>
            </thead>
            <tbody>
              {#each view.stages as s (s.stage)}
                <tr>
                  <th scope="row">{STAGE_LABEL[s.stage]}</th>
                  <td class="num">{hours(s.median_h)}</td>
                  <td class="num">{hours(s.p90_h)}</td>
                  <td class="num">{s.n}</td>
                  <td class="num">{s.waiting}</td>
                  <td>{#if s.oldest}<a class="mono" href={workPath(s.oldest)} onclick={link}>{s.oldest}</a> <span class="muted">{hours(s.oldest_h)}</span>{:else}<span class="muted">–</span>{/if}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </section>

      <section class="block" aria-labelledby="epics-h">
        <header><h2 id="epics-h">Throughput per epic</h2><span class="muted">parts live now; per week, sub-items shipped / PRs merged on them</span></header>
        {#if view.epics.length}
          <div class="scroll">
            <table>
              <thead>
                <tr><th scope="col">Epic</th><th scope="col" class="num">Live</th>{#each view.weeks as w, i (w.start)}<th scope="col" class="num wk" class:old={i < view.weeks.length - 3}>{weekLabel(w.start)}</th>{/each}</tr>
              </thead>
              <tbody>
                {#each view.epics as e (e.id)}
                  <tr>
                    <th scope="row" class="epic"><StatusIcon state={e.stage === 'in_prod' || e.stage === 'qa_verified' ? 'done' : e.stage === 'planned' ? 'todo' : 'in_progress'} /><a class="mono" href={workPath(e.id)} onclick={link}>{e.id}</a><span class="title">{e.title}</span></th>
                    <td class="num">{e.parts?.words ?? ''}</td>
                    {#each view.weeks as w, i (w.start)}<td class="num wk" class:old={i < view.weeks.length - 3} title="{e.shipped[i]} shipped, {e.merged[i]} merged">{e.shipped[i] || e.merged[i] ? `${e.shipped[i]} / ${e.merged[i]}` : '·'}</td>{/each}
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {:else}
          <p class="empty">No epics yet. A top-level item with sub-items is one.</p>
        {/if}
      </section>

      <section class="block" aria-labelledby="who-h">
        <header><h2 id="who-h">Where the flow came from</h2><span class="muted">the team's totals with who did the work, in team order; the owner's line includes every agent session</span></header>
        <div class="scroll">
          <table>
            <thead>
              <tr><th scope="col">Merged / opened / commits</th>{#each view.weeks as w, i (w.start)}<th scope="col" class="num wk" class:old={i < view.weeks.length - 3}>{weekLabel(w.start)}</th>{/each}</tr>
            </thead>
            <tbody>
              <tr class="total">
                <th scope="row">Team</th>
                {#each view.weeks as w, i (w.start)}<td class="num wk" class:old={i < view.weeks.length - 3}>{`${teamTotal('merged', i)} / ${teamTotal('opened', i)} / ${teamTotal('commits', i)}`}</td>{/each}
              </tr>
              {#each view.people as p (p.id)}
                <tr>
                  <th scope="row">{p.name}{p.self ? ' and agents' : ''}</th>
                  {#each view.weeks as w, i (w.start)}<td class="num wk" class:old={i < view.weeks.length - 3}>{p.merged[i] || p.opened[i] || p.commits[i] ? `${p.merged[i]} / ${p.opened[i]} / ${p.commits[i]}` : '·'}</td>{/each}
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
        {#if view.sessions.length}
          <h3>Sessions</h3>
          <ul class="sessions">
            {#each view.sessions as s (s.id)}
              <li><a href={sessionPath(s.id)} onclick={link}>{s.name}</a><span class="muted">{s.commits} commits · {s.prs} PRs opened · {s.items} items</span></li>
            {/each}
          </ul>
        {/if}
      </section>
    </div>
  {/if}
</main>

<style>
  .page {
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }
  .body {
    display: grid;
    align-content: start;
    gap: var(--s6);
    padding: var(--s4) var(--s6) var(--s8);
    max-width: 1100px;
    min-width: 0;
  }
  .err {
    margin: var(--s4) var(--s6);
    color: var(--red-ink);
  }
  .weeks select {
    height: var(--control);
    padding: 0 var(--s2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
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
  h3 {
    margin: var(--s3) 0 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-2);
  }
  .muted {
    color: var(--text-2);
    font-size: var(--text-sm);
    font-weight: 400;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(6, minmax(0, 1fr));
    gap: var(--s3);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .tile {
    display: grid;
    gap: 2px;
    padding: var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    min-width: 0;
  }
  .n {
    font-size: var(--text-xl);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .tl {
    font-weight: 500;
  }
  .ts {
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .spark {
    width: 100%;
    height: 24px;
    margin-top: var(--s1);
  }
  .spark rect {
    fill: var(--g6);
  }
  .spark rect.now {
    fill: var(--accent);
  }
  .scroll {
    overflow-x: auto;
    min-width: 0;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th,
  td {
    padding: 6px var(--s2);
    border-bottom: 1px solid var(--line);
    text-align: left;
    white-space: nowrap;
  }
  thead th {
    color: var(--text-2);
    font-weight: 500;
    font-size: var(--text-xs);
  }
  tbody th {
    font-weight: 500;
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .unknown td {
    color: var(--text-2);
  }
  .total th,
  .total td {
    font-weight: 600;
  }
  .epic {
    display: flex;
    align-items: center;
    gap: var(--s2);
    max-width: 420px;
  }
  .epic .title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sub-h {
    margin: var(--s3) 0 var(--s1);
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .mono {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .sessions {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .sessions li {
    display: flex;
    gap: var(--s2);
    align-items: baseline;
    min-height: 28px;
    font-size: var(--text-sm);
  }
  .empty {
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .skeleton {
    display: block;
    height: 120px;
  }
  @media (max-width: 1000px) {
    .tiles {
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .tiles {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .epic {
      max-width: 160px;
    }
    .old {
      display: none;
    }
    thead th {
      white-space: normal;
    }
    th,
    td {
      padding: 6px 4px;
    }
  }
</style>
