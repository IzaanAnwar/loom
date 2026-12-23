<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import type { PerfSnapshot } from '../../lib/types';

  /** LOOM-574: how fast this server answers each route, as it measured itself (no request data is kept). */
  const BUDGET_MS = 150;
  let snap = $state<PerfSnapshot | null>(null);
  let failed = $state(false);
  async function load() {
    try {
      snap = await api.perf();
      failed = false;
    } catch {
      failed = true;
    }
  }
  onMount(() => {
    void load();
    const t = setInterval(load, 15_000);
    return () => clearInterval(t);
  });
  const over = $derived(snap?.routes.filter((r) => r.p95_ms > BUDGET_MS).length ?? 0);
</script>

<section aria-labelledby="perf-h" data-perf>
  <h2 id="perf-h">
    Performance
    <span class="muted sub">p50 and p95 per route since this server started, measured by the server · budget {BUDGET_MS} ms</span>
  </h2>
  {#if failed && !snap}
    <p class="muted">Couldn't read the timings. <button class="btn small" onclick={load}>Retry</button></p>
  {:else if !snap}
    <p class="muted">Loading…</p>
  {:else if snap.routes.length === 0}
    <p class="muted">No requests timed yet.</p>
  {:else}
    <p class="summary" data-over={over}>
      {#if over === 0}All {snap.routes.length} routes are under {BUDGET_MS} ms at p95.{:else}{over} of {snap.routes.length} routes are over {BUDGET_MS} ms at p95.{/if}
    </p>
    <div class="scroll">
      <table>
        <thead>
          <tr><th scope="col">Route</th><th scope="col" class="num">Requests</th><th scope="col" class="num">p50</th><th scope="col" class="num">p95</th><th scope="col" class="num">Max</th></tr>
        </thead>
        <tbody>
          {#each snap.routes as r (r.route)}
            <tr class:slow={r.p95_ms > BUDGET_MS}>
              <td class="mono">{r.route}</td>
              <td class="num">{r.count}</td>
              <td class="num">{r.p50_ms.toFixed(1)} ms</td>
              <td class="num p95">{r.p95_ms.toFixed(1)} ms</td>
              <td class="num">{r.max_ms.toFixed(1)} ms</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</section>

<style>
  h2 {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: baseline;
    margin: 0 0 var(--s2);
    font-size: var(--text-md);
    font-weight: 600;
  }
  .sub {
    font-weight: 400;
    font-size: var(--text-sm);
  }
  .summary {
    margin: 0 0 var(--s2);
    font-size: var(--text-sm);
  }
  .scroll {
    max-height: 360px;
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th {
    position: sticky;
    top: 0;
    background: var(--surface);
    text-align: left;
    font-weight: 500;
    color: var(--text-2);
    padding: 6px 10px;
    border-bottom: 1px solid var(--line);
  }
  td {
    padding: 5px 10px;
    border-bottom: 1px solid var(--line);
  }
  tr:last-child td {
    border-bottom: 0;
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .mono {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .slow .p95 {
    color: var(--red-ink);
    font-weight: 600;
  }
</style>
