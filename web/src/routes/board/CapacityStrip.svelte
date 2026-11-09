<script lang="ts">
  import type { Capacity, Limit } from '../../lib/types';
  import { human, shortRun } from '../../lib/format';

  let { capacity }: { capacity: Capacity } = $props();

  const LABELS: Record<string, string> = {
    builders: 'builders',
    heavy: 'heavy',
    qa: 'qa',
    'review.owner': 'your reviews',
    'review.team': 'team reviews',
    'review.stale': 'stale',
    ci: 'ci running',
    'model.weekly': '7-day usage',
  };

  function tone(l: Limit) {
    if (l.status === 'full') return l.mode === 'warn' || l.mode === 'show' ? 'warning' : 'critical';
    if (l.status === 'warn' || l.status === 'unknown') return 'warning';
    return 'ok';
  }

  function pct(l: Limit) {
    return l.limit ? Math.min(100, Math.round((l.load / l.limit) * 100)) : 0;
  }

  const conflicts = $derived(capacity.domains.filter((d) => d.conflict || d.lock));
</script>

<section class="strip" aria-label="Capacity">
  {#each capacity.limits as l (l.name)}
    <div class="limit {tone(l)}" data-limit={l.name} title={l.detail ?? `${l.mode} when full`}>
      <span class="name">{LABELS[l.name] ?? l.name}</span>
      <span class="val mono">
        {l.status === 'unknown' ? '—' : l.name === 'model.weekly' ? `${l.load}%` : l.load}{#if l.limit !== null}<span class="muted"
            >/{l.name === 'model.weekly' ? `${l.limit}%` : l.limit}</span
          >{/if}
      </span>
      {#if l.limit !== null}
        <span class="bar" aria-hidden="true"><span style:width="{pct(l)}%"></span></span>
      {/if}
      {#if l.status !== 'ok'}<span class="state">{l.status}</span>{/if}
    </div>
  {/each}
  {#each conflicts as d (d.name)}
    <div class="limit {d.conflict ? 'warning' : 'ok'}" title={d.lock?.command ?? d.runs.map(shortRun).join(', ')}>
      <span class="name">{d.name}</span>
      {#if d.lock}
        <span class="val mono">pid {d.lock.pid}</span>
      {/if}
      {#if d.conflict}<span class="state">conflict · {d.runs.length} runs</span>{/if}
    </div>
  {/each}
  {#if capacity.queued.length}
    <div class="limit warning" title={capacity.queued.map((q) => `${q.work_id ?? '?'} ${q.kind}`).join(', ')}>
      <span class="name">queued</span>
      <span class="val mono">{capacity.queued.length}</span>
      <span class="state">{capacity.queued.map((q) => `${q.work_id ?? shortRun(q.run_id)} ${human(q.kind)}`).join(' · ')}</span>
    </div>
  {/if}
</section>

<style>
  .strip {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 18px;
    padding: 8px 16px;
    border-bottom: 1px solid var(--divider);
    align-items: center;
  }
  .limit {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: var(--text-sm);
    padding-left: 8px;
  }
  .name {
    color: var(--muted);
    font-weight: 600;
  }
  .bar {
    width: 36px;
    height: 4px;
    border-radius: 2px;
    background: var(--divider);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--muted);
  }
  .critical .bar span {
    background: var(--critical);
  }
  .warning .bar span {
    background: var(--warning);
  }
  .state {
    font-size: var(--text-xs);
    font-weight: 600;
  }
  .critical .state {
    color: var(--critical-ink);
  }
  .warning .state {
    color: var(--warning-ink);
  }
</style>
