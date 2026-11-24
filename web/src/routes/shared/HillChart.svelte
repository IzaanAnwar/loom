<script lang="ts">
  import type { Hill } from '../../lib/types';

  /** CER-493: epics on a hill, from facts: uphill is figuring it out, downhill is building what is known. */
  let { hills }: { hills: Hill[] } = $props();
  const y = (x: number) => 60 - 48 * Math.sin((Math.PI * x) / 100);
</script>

{#if hills.length}
  <figure class="hill">
    <svg viewBox="0 0 200 74" role="img" aria-label="Hill chart: {hills.length} epics">
      <path d="M0,60 C40,60 45,12 100,12 C155,12 160,60 200,60" class="curve" />
      <line x1="100" y1="10" x2="100" y2="64" class="mid" />
      {#each hills as h (h.work_id)}
        <circle cx={h.x * 2} cy={y(h.x)} r="3.5" class:stuck={h.stuck}><title>{h.work_id} {h.title}: {h.x}%{h.stuck ? ', not moved for days' : ''}</title></circle>
      {/each}
      <text x="4" y="72">figuring it out</text>
      <text x="196" y="72" text-anchor="end">making it happen</text>
    </svg>
    <figcaption>
      {#each hills as h (h.work_id)}<span class:stuck={h.stuck}>{h.work_id} {h.x}%{h.stuck ? ' · stuck' : ''}</span>{/each}
    </figcaption>
  </figure>
{/if}

<style>
  .hill {
    margin: 8px 0;
    max-width: 520px;
  }
  svg {
    width: 100%;
    height: auto;
  }
  .curve {
    fill: none;
    stroke: var(--border);
    stroke-width: 1.5;
  }
  .mid {
    stroke: var(--border);
    stroke-dasharray: 2 3;
  }
  circle {
    fill: var(--accent, currentColor);
  }
  circle.stuck {
    fill: var(--warning);
  }
  text {
    font-size: 7px;
    fill: var(--muted, currentColor);
  }
  figcaption {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 10px;
    font-size: 12px;
  }
  figcaption .stuck {
    color: var(--warning);
  }
</style>
