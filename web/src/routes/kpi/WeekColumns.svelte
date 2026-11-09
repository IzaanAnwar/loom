<script lang="ts">
  import type { KpiValue, Unit } from './types';
  import { value, weekLabel } from './format';

  let { groups, unit, label }: { groups: KpiValue[]; unit: Unit; label: string } = $props();

  let W = $state(600);
  const H = 120;
  const base = H - 18;
  const max = $derived(unit === 'ratio' ? 1 : Math.max(...groups.map((g) => g.value ?? 0), 0));
  const slot = $derived(W / Math.max(groups.length, 1));
  const colW = $derived(Math.min(36, slot * 0.6));
  let hover = $state<number | null>(null);

  // A column rounded (4px) at its top, anchored to the baseline.
  function column(x: number, h: number): string {
    if (h <= 0) return '';
    const r = Math.min(4, colW / 2, h);
    const top = base - h;
    return `M${x},${base} V${top + r} Q${x},${top} ${x + r},${top} H${x + colW - r} Q${x + colW},${top} ${x + colW},${top + r} V${base} Z`;
  }
  const height = (v: number | null) => (v === null || max === 0 ? 0 : (v / max) * (base - 14));
  const last = $derived(groups.length - 1);
</script>

<figure class="weeks" bind:clientWidth={W}>
  <svg viewBox={`0 0 ${Math.max(W, 1)} ${H}`} role="img" aria-label={`${label} per week`}>
    <line class="axis" x1="0" x2={W} y1={base} y2={base} />
    {#each groups as g, i (g.key)}
      {@const x = i * slot + (slot - colW) / 2}
      <g
        role="presentation"
        onmouseenter={() => (hover = i)}
        onmouseleave={() => (hover = null)}
      >
        <rect class="hit" x={i * slot} y="0" width={slot} height={H} />
        <path class="mark" class:on={hover === i} d={column(x, height(g.value))}>
          <title>{g.key}: {value(g.value, unit)} (n={g.n})</title>
        </path>
        <text class="tick" x={x + colW / 2} y={H - 4} text-anchor="middle">{weekLabel(g.key)}</text>
        {#if i === last || hover === i}
          <text class="label" x={x + colW / 2} y={base - height(g.value) - 4} text-anchor="middle">
            {value(g.value, unit)}
          </text>
        {/if}
      </g>
    {/each}
  </svg>
  <figcaption class="sr-only">
    {#each groups as g (g.key)}{g.key}: {value(g.value, unit)}. {/each}
  </figcaption>
</figure>

<style>
  .weeks {
    margin: 8px 0 4px;
  }
  svg {
    width: 100%;
    height: 120px;
    display: block;
    overflow: visible;
  }
  .axis {
    stroke: var(--divider);
    stroke-width: 1;
  }
  .hit {
    fill: transparent;
  }
  .mark {
    fill: var(--brand);
  }
  .mark.on {
    fill: var(--primary);
  }
  .tick {
    fill: var(--muted);
    font: 450 11px var(--font);
  }
  .label {
    fill: var(--fg);
    font: 550 11px var(--mono);
  }
</style>
