<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { live as stream } from '../../lib/live.svelte';
  import { throttle } from '../../lib/throttle';
  import Columns from '../../lib/charts/Columns.svelte';
  import { duration, shortDay } from '../../lib/charts/scale';
  import IdRef from '../../lib/IdRef.svelte';
  import ListPanel from '../../lib/ListPanel.svelte';
  import type { ReleaseRow, Train, TrainState } from '../../lib/types';

  /** LOOM-582: Shipping at a glance: one line per service (shippable or blocked, and why), each blocking reason once
   *  with the items it holds, a filter for the service blocks below, and the release history (releases per week,
   *  merge to release time). */
  let { train, filter = $bindable('all') }: { train: Train; filter?: 'all' | 'blocked' | 'ready' } = $props();
  let releases = $state<ReleaseRow[]>([]);
  let list = $state<{ title: string; rows: { id: string; title: string }[] } | null>(null);
  // Read on open and again when a release is recorded; the newest read wins.
  let relReq = 0;
  function loadReleases() {
    const mine = ++relReq;
    void api.releases().then(
      (r) => mine === relReq && (releases = r.releases),
      () => {},
    );
  }
  const releasesLater = throttle(loadReleases, 1000);
  onMount(loadReleases);
  // Also on every train reload: several events in one stream chunk show only the last as lastEvent.
  $effect(() => {
    const e = stream.lastEvent;
    if (e && e.type.startsWith('release.')) releasesLater();
  });
  let firstTrain = true;
  $effect(() => {
    void train;
    if (firstTrain) firstTrain = false;
    else releasesLater();
  });

  const WORD: Record<TrainState, string> = { ready: 'ready', ready_after: 'ready after', blocked: 'blocked', empty: 'nothing to ship' };
  const live = $derived(train.services.filter((s) => s.state !== 'empty'));
  const idleKeys = $derived(train.services.filter((s) => s.state === 'empty').map((s) => s.key));
  const counts = $derived({
    blocked: live.filter((s) => s.state === 'blocked').length,
    ready: live.filter((s) => s.state === 'ready' || s.state === 'ready_after').length,
  });
  /** Each check that holds an item back, once, with the items it holds (across services). */
  const reasons = $derived.by(() => {
    const by: Record<string, { id: string; title: string; service: string }[]> = {};
    for (const s of live) {
      for (const it of s.items) {
        for (const c of it.matrix.cells.filter((c) => c.mark === 'no')) {
          const rows = (by[c.label] ??= []);
          if (!rows.some((r) => r.id === it.id)) rows.push({ id: it.id, title: it.title, service: s.key });
        }
      }
    }
    return Object.entries(by).sort((a, b) => b[1].length - a[1].length);
  });
  // Release history: releases per week over twelve weeks, and the median merge-to-release time of their items.
  const weeks = $derived.by(() => {
    // Weeks start on Monday at local midnight, the current week last; built by calendar days, so a daylight-saving
    // change moves no edge.
    const n = new Date();
    const monday = (back: number) =>
      new Date(n.getFullYear(), n.getMonth(), n.getDate() - ((n.getDay() + 6) % 7) - 7 * back).getTime();
    const out = Array.from({ length: 12 }, (_, i) => ({ start: monday(11 - i), end: monday(10 - i), rels: [] as ReleaseRow[] }));
    for (const r of releases) {
      const t = Date.parse(r.recorded_at);
      const w = out.find((x) => t >= x.start && t < x.end);
      if (w) w.rels.push(r);
    }
    return out;
  });
  const leadHours = $derived.by(() => {
    const merged: Record<string, number> = {};
    for (const s of train.services) for (const it of s.items) for (const p of it.prs) if (p.merged_at) merged[it.id] = Date.parse(p.merged_at);
    const hours = releases.flatMap((r) => r.work_ids.filter((w) => w in merged).map((w) => (Date.parse(r.recorded_at) - merged[w]) / 3_600_000)).filter((h) => h >= 0);
    hours.sort((a, b) => a - b);
    return hours.length ? hours[Math.floor(hours.length / 2)] : null;
  });
</script>

<section class="overview" aria-label="Shipping overview" data-shipping>
  <ul class="strip" aria-label="Services">
    {#each live as s (s.key)}
      <li class="svc {s.state}" data-strip={s.key}>
        <a href="#svc-{s.key}">{s.key}</a>
        <span class="state">{WORD[s.state]}{s.state === 'ready_after' ? ` ${s.after.join(', ')}` : ''}</span>
        <span class="meta">{s.items.length} item{s.items.length === 1 ? '' : 's'}{s.tag ? ` · prod ${s.tag}` : ''}</span>
      </li>
    {/each}
    {#if idleKeys.length}
      <li class="svc empty" data-strip-idle><span class="state">nothing to ship</span><span class="meta">{idleKeys.join(', ')}</span></li>
    {/if}
  </ul>

  <div class="grid">
    <div class="reasons">
      <h2>What holds items back <span class="muted">each check once, with its items</span></h2>
      {#if reasons.length === 0}
        <p class="muted">Nothing: every item has its proof.</p>
      {:else}
        <ul>
          {#each reasons as [label, rows] (label)}
            <li>
              <button class="reason" onclick={() => (list = { title: `Missing: ${label}`, rows })}>
                <span class="l">{label}</span><span class="n">{rows.length}</span>
              </button>
              <span class="items">
                {#each rows.slice(0, 4) as r (r.id)}<IdRef id={r.id} />{/each}{rows.length > 4 ? ` +${rows.length - 4}` : ''}
              </span>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
    <Columns
      title="Release history"
      note={leadHours == null ? 'releases per week' : `releases per week · merge to release ${duration(leadHours)} median`}
      labels={weeks.map((w) => shortDay(new Date(w.start).toISOString()))}
      series={[{ key: 'releases', label: 'Releases', values: weeks.map((w) => w.rels.length) }]}
      height={140}
      onpick={(i) => {
        // One row per item, naming every release of the week that carried it (one per service tag line).
        const byItem: Record<string, { id: string; title: string; rels: string[] }> = {};
        for (const r of weeks[i].rels)
          for (const w of r.work) (byItem[w.id] ??= { id: w.id, title: w.title, rels: [] }).rels.push(r.id);
        const rows = Object.values(byItem).map((x) => ({ id: x.id, title: `${x.title} · ${x.rels.join(', ')}` }));
        list = { title: `Released in the week of ${shortDay(new Date(weeks[i].start).toISOString())}`, rows };
      }}
    />
  </div>
  <div class="row">
    <div class="filters" role="radiogroup" aria-label="Show services">
      {#each [{ k: 'all', l: `All ${live.length}` }, { k: 'blocked', l: `Blocked ${counts.blocked}` }, { k: 'ready', l: `Ready ${counts.ready}` }] as const as f (f.k)}
        <label class:on={filter === f.k}><input type="radio" name="ship-filter" checked={filter === f.k} onchange={() => (filter = f.k)} />{f.l}</label>
      {/each}
    </div>
  </div>
</section>
{#if list}<ListPanel title={list.title} rows={list.rows} onclose={() => (list = null)} />{/if}

<style>
  .overview {
    display: grid;
    gap: var(--s4);
    margin-bottom: var(--s3);
  }
  .strip {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
    gap: 1px;
    margin: 0;
    padding: 0;
    list-style: none;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    overflow: hidden;
  }
  .svc {
    border-right: 1px solid var(--line);
    border-bottom: 1px solid var(--line);
    display: grid;
    gap: 2px;
    align-content: start;
    padding: var(--s2) var(--s3);
    background: var(--surface);
    font-size: var(--text-sm);
  }
  .svc a {
    font-weight: 600;
    color: var(--text);
    text-decoration: none;
  }
  .svc a:hover {
    text-decoration: underline;
  }
  .state {
    font-size: var(--text-xs);
    font-weight: 500;
  }
  .ready .state {
    color: var(--success-ink);
  }
  .ready_after .state {
    color: var(--warning-ink);
  }
  .blocked .state {
    color: var(--critical-ink);
  }
  .empty .state,
  .meta {
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .filters {
    display: inline-flex;
    gap: 4px;
    font-size: var(--text-xs);
  }
  .filters label {
    padding: 2px 10px;
    border-radius: var(--radius-pill);
    border: 1px solid var(--line);
    color: var(--text-2);
    cursor: pointer;
  }
  .filters label.on {
    color: var(--text);
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .filters label:has(input:focus-visible) {
    outline: 2px solid var(--accent);
  }
  .filters input {
    position: absolute;
    opacity: 0;
    pointer-events: none;
  }
  .grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.4fr);
    gap: var(--s5);
    align-items: start;
  }
  h2 {
    margin: 0 0 var(--s2);
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .muted {
    color: var(--text-2);
    font-weight: 400;
  }
  .reasons ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
  .reasons li {
    display: grid;
    gap: 2px;
    padding: var(--cell-y) var(--cell-x);
    border-bottom: 1px solid var(--line);
  }
  .reasons li:last-child {
    border-bottom: 0;
  }
  .reason {
    all: unset;
    display: flex;
    gap: var(--s2);
    cursor: pointer;
    font-size: var(--text-sm);
  }
  .reason:hover .l {
    text-decoration: underline;
  }
  .reason:focus-visible {
    outline: 2px solid var(--accent);
  }
  .n {
    margin-left: auto;
    font-variant-numeric: tabular-nums;
    color: var(--text-2);
  }
  .items {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  @media (max-width: 720px) {
    .grid {
      grid-template-columns: 1fr;
    }
  }
</style>
