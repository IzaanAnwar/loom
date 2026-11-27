<script lang="ts">
  import ChartFrame from './ChartFrame.svelte';
  import { duration, durationTicks, linear, quantile, shortDay } from './scale';

  /** CER-574: one dot per item, when it finished (x) against how long it took (y, hours), with the 50th and 85th
   *  percentile lines; a dot opens its item (`onpick`). The cycle-time scatter of flow planning. */
  type Point = { id: string; label: string; at: string; hours: number };
  let {
    title,
    note,
    points,
    height = 160,
    onpick,
  }: { title: string; note?: string; points: Point[]; height?: number; onpick?: (id: string) => void } = $props();

  let width = $state(480);
  let hover = $state<Point | null>(null);
  const PAD = { top: 10, right: 12, bottom: 22, left: 36 };
  const times = $derived(points.map((p) => new Date(p.at).getTime()).filter((t) => !Number.isNaN(t)));
  const t0 = $derived(times.length ? Math.min(...times) : 0);
  const t1 = $derived(times.length ? Math.max(...times) : 1);
  const hours = $derived(points.map((p) => p.hours));
  const p50 = $derived(quantile(hours, 0.5));
  const p85 = $derived(quantile(hours, 0.85));
  const max = $derived(Math.max(1, ...hours));
  const yTicks = $derived(durationTicks(max, 4));
  const y = $derived(linear([0, yTicks[yTicks.length - 1] ?? max], [height - PAD.bottom, PAD.top]));
  /** 4% of air at each end, so no dot sits on an axis. */
  const slack = $derived(Math.max(1, (t1 - t0) * 0.04));
  const x = $derived(linear([t0 - slack, t1 + slack], [PAD.left, width - PAD.right]));
  const xTicks = $derived.by(() => {
    const n = Math.max(2, Math.min(6, Math.floor((width - PAD.left - PAD.right) / 80)));
    return Array.from({ length: n }, (_, i) => t0 + ((t1 - t0) * i) / (n - 1));
  });
  const table = $derived({
    head: ['Item', 'Finished', 'Took'],
    rows: [...points].sort((a, b) => b.hours - a.hours).map((p) => [`${p.id} ${p.label}`, shortDay(p.at), duration(p.hours)]),
  });
  const summary = $derived(
    `${title}: ${points.length} items; half took ${p50 == null ? '–' : duration(p50)} or less, 85% ${p85 == null ? '–' : duration(p85)} or less`,
  );
</script>

<ChartFrame
  {title}
  {note}
  {table}
  legend={[
    { label: 'Within 85%', color: 'var(--series-1)' },
    { label: 'Slower than 85%', color: 'var(--series-1)', hollow: true },
  ]}
>
  <div class="plot" bind:clientWidth={width}>
    <svg {width} {height} role="img" aria-label={summary}>
      {#each yTicks as t (t)}
        <line class="grid" x1={PAD.left} x2={width - PAD.right} y1={y(t)} y2={y(t)} />
        <text class="tick" x={PAD.left - 6} y={y(t)} dy="0.32em" text-anchor="end">{duration(t)}</text>
      {/each}
      {#each xTicks as t, i (i)}
        <text class="tick" x={x(t)} y={height - 6} text-anchor={i === 0 ? 'start' : i === xTicks.length - 1 ? 'end' : 'middle'}>
          {shortDay(new Date(t).toISOString())}
        </text>
      {/each}
      <line class="axis" x1={PAD.left} x2={width - PAD.right} y1={y(0)} y2={y(0)} />
      {#each [{ q: p50, name: '50%' }, { q: p85, name: '85%' }] as ref (ref.name)}
        {#if ref.q != null}
          <line class="ref" x1={PAD.left} x2={width - PAD.right} y1={y(ref.q)} y2={y(ref.q)} />
          <text class="ref-label" x={PAD.left + 4} y={y(ref.q)} dy="-4">{ref.name} took {duration(ref.q)} or less</text>
        {/if}
      {/each}
      {#each points as p (p.id)}
        {@const cx = x(new Date(p.at).getTime())}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (tabindex is set only with role="button") -->
        <g
          class="pt"
          class:over={p85 != null && p.hours > p85}
          role={onpick ? 'button' : 'presentation'}
          tabindex={onpick ? 0 : undefined}
          aria-label="{p.id} {p.label}: {duration(p.hours)}, finished {shortDay(p.at)}"
          onmouseenter={() => (hover = p)}
          onmouseleave={() => (hover = null)}
          onfocus={() => (hover = p)}
          onblur={() => (hover = null)}
          onclick={() => onpick?.(p.id)}
          onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), onpick?.(p.id))}
        >
          <circle class="hit" {cx} cy={y(p.hours)} r="9" />
          <circle class="dot" {cx} cy={y(p.hours)} r="4" />
        </g>
      {/each}
    </svg>
    {#if hover}
      <div class="tip" role="status" style:left="{Math.min(width - 200, Math.max(0, x(new Date(hover.at).getTime()) - 90))}px">
        <strong>{hover.id}</strong>
        <span class="t">{hover.label}</span>
        <span>Took <b>{duration(hover.hours)}</b> · finished {shortDay(hover.at)}</span>
      </div>
    {/if}
  </div>
</ChartFrame>

<style>
  .plot {
    position: relative;
    min-width: 0;
  }
  svg {
    display: block;
    overflow: visible;
  }
  .grid {
    stroke: var(--grid);
  }
  .axis {
    stroke: var(--line-strong);
  }
  .tick,
  .ref-label {
    fill: var(--text-2);
    font-size: 10px;
    font-variant-numeric: tabular-nums;
  }
  .ref {
    stroke: var(--text-3);
    stroke-dasharray: 4 3;
  }
  .hit {
    fill: transparent;
  }
  .dot {
    fill: var(--series-1);
    stroke: var(--surface);
    stroke-width: 2;
  }
  .pt.over .dot {
    fill: var(--surface);
    stroke: var(--series-1);
    stroke-width: 1.5;
  }
  .pt {
    cursor: pointer;
    outline: none;
  }
  .pt[role='presentation'] {
    cursor: default;
  }
  .pt:hover .dot,
  .pt:focus-visible .dot {
    stroke: var(--accent);
  }
  .tip {
    position: absolute;
    top: 0;
    width: 190px;
    display: grid;
    gap: 2px;
    padding: 6px 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-raised);
    box-shadow: var(--shadow-float);
    font-size: var(--text-xs);
    color: var(--text-2);
    pointer-events: none;
    z-index: 2;
  }
  .tip strong {
    color: var(--text);
    font-family: var(--mono);
  }
  .tip .t {
    color: var(--text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tip b {
    color: var(--text);
  }
</style>
