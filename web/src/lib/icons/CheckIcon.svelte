<script lang="ts">
  import type { CiState } from '../types';

  let { state, size = 14 }: { state: CiState; size?: number } = $props();
  const LABEL: Record<CiState, string> = {
    none: 'no checks',
    pending: 'checks running',
    success: 'checks passed',
    failure: 'checks failed',
  };
</script>

<svg class="ck {state}" viewBox="0 0 16 16" width={size} height={size} role="img" aria-label={LABEL[state]}>
  <title>{LABEL[state]}</title>
  {#if state === 'success'}
    <circle cx="8" cy="8" r="6.5" class="fill" /><path d="M5.2 8.2l1.9 1.9 3.7-4" class="mark" />
  {:else if state === 'failure'}
    <circle cx="8" cy="8" r="6.5" class="fill" /><path d="M5.8 5.8l4.4 4.4M10.2 5.8l-4.4 4.4" class="mark" />
  {:else if state === 'pending'}
    <circle cx="8" cy="8" r="5.6" class="ring" /><circle cx="8" cy="8" r="2" class="fill" />
  {:else}
    <circle cx="8" cy="8" r="5.6" class="ring" stroke-dasharray="2 2.4" />
  {/if}
</svg>

<style>
  .ck {
    flex: none;
    color: var(--text-3);
  }
  .success {
    color: var(--green);
  }
  .failure {
    color: var(--red);
  }
  .pending {
    color: var(--yellow);
  }
  .fill {
    fill: currentColor;
  }
  .ring {
    fill: none;
    stroke: currentColor;
    stroke-width: 1.5;
  }
  .mark {
    fill: none;
    stroke: var(--surface);
    stroke-width: 1.7;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
</style>
