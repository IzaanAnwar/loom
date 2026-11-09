<script lang="ts">
  import type { KpiValue, Unit } from './types';
  import { value } from './format';

  let { groups, unit, label }: { groups: KpiValue[]; unit: Unit; label: string } = $props();

  const max = $derived(unit === 'ratio' ? 1 : Math.max(...groups.map((g) => g.value ?? 0), 0));
  const width = (v: number | null) => (v === null || max === 0 ? 0 : (v / max) * 100);

  // A bar whose end away from the baseline is rounded (4px), drawn in a 100 x 10 box.
  function bar(w: number): string {
    if (w <= 0) return '';
    const r = Math.min(4, w / 2);
    return `M0,0 H${w - r} Q${w},0 ${w},${r} V${10 - r} Q${w},10 ${w - r},10 H0 Z`;
  }
</script>

<ul class="bars" aria-label={`${label} by group`}>
  {#each groups as g (g.key)}
    <li>
      <span class="key" title={g.key}>{g.key}</span>
      <svg viewBox="0 0 100 10" preserveAspectRatio="none" aria-hidden="true">
        <rect class="track" x="0" y="0" width="100" height="10" rx="4" />
        <path class="mark" d={bar(width(g.value))}><title>{g.key}: {value(g.value, unit)} (n={g.n})</title></path>
      </svg>
      <span class="val">{value(g.value, unit)}<span class="n">n={g.n}</span></span>
    </li>
  {/each}
</ul>

<style>
  .bars {
    list-style: none;
    margin: 8px 0 4px;
    padding: 0;
    display: grid;
    gap: 6px;
  }
  li {
    display: grid;
    grid-template-columns: minmax(80px, 200px) 1fr auto;
    align-items: center;
    gap: 10px;
  }
  .key {
    color: var(--muted);
    font-size: var(--text-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  svg {
    width: 100%;
    height: 10px;
    display: block;
  }
  .track {
    fill: var(--divider);
    opacity: 0.6;
  }
  .mark {
    fill: var(--brand);
  }
  li:hover .mark {
    fill: var(--primary);
  }
  .val {
    font: 550 12px/1.45 var(--mono);
    min-width: 64px;
    text-align: right;
  }
  .n {
    color: var(--muted);
    margin-left: 6px;
    font-weight: 450;
  }
  @media (max-width: 520px) {
    li {
      grid-template-columns: minmax(60px, 110px) 1fr auto;
      gap: 8px;
    }
    .n {
      display: none;
    }
  }
</style>
