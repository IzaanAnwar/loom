<script lang="ts">
  import type { Priority } from '../types';

  let { priority }: { priority: Priority } = $props();
  const BARS: Record<Priority, number> = { urgent: 0, high: 3, medium: 2, low: 1, none: 0 };
</script>

<svg class="pi {priority}" viewBox="0 0 16 16" width="14" height="14" role="img" aria-label="{priority} priority">
  <title>{priority} priority</title>
  {#if priority === 'urgent'}
    <rect x="2" y="2" width="12" height="12" rx="3" class="fill" />
    <path d="M8 4.8v4" class="mark" /><circle cx="8" cy="11.2" r="0.9" fill="var(--card)" />
  {:else if priority === 'none'}
    <path d="M3 8h2M7 8h2M11 8h2" class="dash" />
  {:else}
    {#each [0, 1, 2] as i (i)}
      <rect x={3 + i * 4} y={10 - i * 3} width="2.4" height={3 + i * 3} rx="0.6" class:on={i < BARS[priority]} />
    {/each}
  {/if}
</svg>

<style>
  .pi {
    flex: none;
    color: var(--muted);
  }
  .urgent {
    color: var(--critical);
  }
  rect {
    fill: var(--border);
  }
  rect.on,
  .fill {
    fill: currentColor;
  }
  .mark,
  .dash {
    fill: none;
    stroke-width: 1.6;
    stroke-linecap: round;
  }
  .mark {
    stroke: var(--card);
  }
  .dash {
    stroke: currentColor;
  }
</style>
