<script lang="ts">
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago, agoText, clockTime } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { link } from '../../lib/router.svelte';
  import type { Home } from '../../lib/types';
  import SyncedAt from '../shared/SyncedAt.svelte';
  import { bytes } from './words';

  /** The sync's health and the machine: one line when all is well, an alert when the sync fails or stalls. */
  let { home, alertsOnly = false }: { home: Home; alertsOnly?: boolean } = $props();

  let asked = $state(false);
  const sync = $derived(home.sync);
  const failing = $derived(!!sync.error_at && (!sync.ok_at || sync.error_at > sync.ok_at));
  const m = $derived(home.machine);
  const free = $derived(m.disk_free_bytes);
  const diskTone = $derived(free === null ? '' : free < 10 * 1024 ** 3 ? 'critical' : free < 20 * 1024 ** 3 ? 'warning' : 'ok');
  const heavy = $derived(m.locks.find((l) => l.domain === 'heavy'));
  const access = $derived(m.full_access);
  const health = $derived(m.health);
  const facts = $derived(m.facts);
  const over = (name: string) => health?.checks.some((c) => c.name === name && !c.ok) ?? false;

  async function syncNow() {
    asked = true;
    try {
      await api.syncNow();
      live.toast('Sync asked for; GitHub data refreshes within seconds.', 'info');
    } catch (e) {
      live.toast(`Couldn't ask for a sync: ${(e as Error).message}`);
    } finally {
      setTimeout(() => (asked = false), 5000);
    }
  }
</script>

{#if home.sync_stalled}
  <div class="strip {failing ? 'critical' : 'warning'}" role={failing ? 'alert' : 'status'} data-sync="stalled">
    <span>{home.sync_stalled}</span>
    <button class="btn small" onclick={syncNow} disabled={asked}>Sync now</button>
  </div>
{:else if failing}
  <div class="strip critical" role="alert" data-sync="failing">
    <strong>GitHub sync is failing.</strong>
    <span class="err">{sync.error}</span>
    <span class="muted">Last success {sync.ok_at ? `${agoText(sync.ok_at, clock.now)} (${clockTime(sync.ok_at)})` : 'never'}; tried {sync.error_at ? agoText(sync.error_at, clock.now) : ''}.</span>
    <button class="btn small" onclick={syncNow} disabled={asked}>Retry now</button>
  </div>
{/if}

{#if alertsOnly && access}
<div class="strip line" aria-label="Full access">
  {#if access}
    <span class="part access" data-access="full" title={access.until ? `Until ${clockTime(access.until)}` : 'Until revoked'}>
      <span class="mark" aria-hidden="true"></span>Agents: full access since {clockTime(access.granted_at)} ({agoText(access.granted_at, clock.now)}), by {access.granted_by}
    </span>
  {/if}
</div>
{/if}
{#if !alertsOnly}
<div class="strip line" aria-label="Sync and machine">
  {#if access}
    <span class="part access" data-access="full" title={access.until ? `Until ${clockTime(access.until)}` : 'Until revoked'}>
      <span class="mark" aria-hidden="true"></span>Agents: full access since {clockTime(access.granted_at)} ({agoText(access.granted_at, clock.now)}), by {access.granted_by}
    </span>
  {/if}
  <span class="part" data-sync={failing ? 'failing' : 'ok'}>
    <SyncedAt at={sync.ok_at} />
    {#if sync.warnings.length}
      <span class="chip warning" title={sync.warnings.join('\n')}>{sync.warnings.length} partial</span>
    {/if}
    <button class="link" onclick={syncNow} disabled={asked}>{asked ? 'Syncing…' : 'Sync now'}</button>
  </span>
  <span class="part disk {diskTone}" title={m.disk_path}>
    <span class="mark" aria-hidden="true"></span>Disk {bytes(free)} free{m.disk_total_bytes ? ` of ${bytes(m.disk_total_bytes)}` : ''}
    {#if diskTone === 'critical'}<span class="chip critical">low</span>{:else if diskTone === 'warning'}<span class="chip warning">under 20 GB</span>{/if}
  </span>
  {#if facts}
    <span class="part" class:over={over('memory')} data-guard="memory">Memory {facts.free_memory_pct === null ? '?' : `${Math.round(facts.free_memory_pct)}%`} free</span>
    <span class="part" class:over={over('swap')} data-guard="swap">Swap {bytes(facts.swap_used_bytes)}</span>
    <span class="part" class:over={over('load')} data-guard="load">Load {facts.load_1m === null ? '?' : facts.load_1m.toFixed(1)}</span>
  {/if}
  {#if health}
    <a class="part verdict" class:over={!health.ok} href="/coord" onclick={link} data-health={health.ok ? 'ok' : 'wait'} title={health.checks.map((c) => c.text).join('\n')}>
      <span class="mark" aria-hidden="true"></span>{health.ok ? 'Heavy runs: ok' : `Heavy runs wait: ${health.why}`}
    </a>
  {/if}
  <span class="part">
    Heavy lock:
    {#if heavy}
      <span title={heavy.command ?? ''}>held{heavy.command ? ` by ${heavy.command}` : ''} · {ago(heavy.acquired_at, clock.now)}</span>
    {:else if m.heavy_dir}
      <span title={m.heavy_dir.path}>shared lock file{m.heavy_dir.since ? ` · ${ago(m.heavy_dir.since, clock.now)} old` : ''}</span>
    {:else}
      free
    {/if}
  </span>

</div>
{/if}

<style>
  .strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 16px;
    font-size: var(--text-sm);
  }
  .strip.critical {
    padding: 8px 12px;
    border: 1px solid var(--critical);
    border-radius: var(--radius);
    background: var(--critical-soft);
    color: var(--critical-ink);
  }
  .strip.warning {
    padding: 8px 12px;
    border: 1px solid var(--warning);
    border-radius: var(--radius);
    background: var(--warning-soft);
    color: var(--warning-ink);
  }
  .err {
    font-family: var(--mono);
    font-size: var(--text-xs);
    word-break: break-word;
  }
  .line {
    color: var(--muted);
  }
  .part {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .mark {
    width: 8px;
    height: 8px;
    border-radius: 2px;
    border: 1.5px solid currentColor;
  }
  .disk.ok .mark {
    background: currentColor;
  }
  .access {
    color: var(--warning-ink);
  }
  .over {
    color: var(--critical-ink);
  }
  .verdict {
    text-decoration: none;
    color: inherit;
  }
  .verdict:not(.over) .mark {
    background: currentColor;
  }
  .verdict.over {
    color: var(--critical-ink);
  }
  .verdict:hover {
    text-decoration: underline;
  }
  .disk.warning {
    color: var(--warning-ink);
  }
  .disk.critical {
    color: var(--critical-ink);
  }
  .link {
    all: unset;
    cursor: pointer;
    color: var(--primary);
    font-weight: 600;
  }
  .link:hover {
    text-decoration: underline;
  }
  .link:focus-visible {
    outline: 2px solid var(--brand);
    outline-offset: 2px;
  }
  .link:disabled {
    color: var(--muted);
    cursor: default;
  }
</style>
