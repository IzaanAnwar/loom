<script lang="ts">
  import type { ExecSummary } from '../types';
  import { execText } from '../format';
  import StatusIcon from './StatusIcon.svelte';

  /** What the item's agents are doing, by their worst run: running, waiting on you, stalled, lost. Quiet when idle. */
  let { summary, words = true }: { summary: ExecSummary; words?: boolean } = $props();

  const SHOWN = new Set(['running', 'validating', 'awaiting_owner', 'stalled', 'lost', 'interrupted', 'failed', 'queued']);
  const WORD: Record<string, string> = {
    running: 'running',
    validating: 'checking',
    awaiting_owner: 'waiting on you',
    stalled: 'stalled',
    lost: 'stopped (no reply)',
    interrupted: 'stopped (session ended)',
    failed: 'failed',
    queued: 'queued',
  };
  const worst = $derived(summary.worst && SHOWN.has(summary.worst) ? summary.worst : null);
  /** Waiting on you is the waiting orange everywhere (the hub's waits too); a stuck run is amber, a lost one red. */
  const tone = $derived(
    worst === 'lost' || worst === 'failed'
      ? 'bad'
      : worst === 'awaiting_owner'
        ? 'wait'
        : worst === 'stalled' || worst === 'interrupted'
          ? 'warn'
          : 'on',
  );
</script>

{#if worst}
  <span class="agent {tone}" title={execText(summary.counts)}>
    <StatusIcon state={worst} label={execText(summary.counts)} />
    {#if words}<span>{WORD[worst]}</span>{/if}
    {#if worst === 'running' || worst === 'validating'}<span class="pulse" aria-hidden="true"></span>{/if}
  </span>
{/if}

<style>
  .agent {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 20px;
    padding: 0 6px 0 4px;
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    font-weight: 500;
    white-space: nowrap;
  }
  /* The icon takes the chip's own text colour: one colour per chip. */
  .agent :global(.si) {
    color: currentColor;
  }
  .on {
    color: var(--accent-ink);
    background: var(--accent-soft);
  }
  .wait {
    color: var(--waiting-ink);
    background: var(--waiting-soft);
  }
  .warn {
    color: var(--amber-ink);
    background: var(--amber-soft);
  }
  .bad {
    color: var(--red-ink);
    background: var(--red-soft);
  }
  .pulse {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--accent);
    animation: pulse 1.6s var(--ease) infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.25;
    }
  }
</style>
