<script lang="ts">
  import ChartFrame from './ChartFrame.svelte';
  import { SERIES, compact, linear, ticks } from './scale';

  /** LOOM-574: change over time as 2px lines (a burn-up: scope dashed, done solid), with a crosshair that reads every
   *  series at the hovered point; clicking a point asks for the list behind it (`onpick`). */
  type Series = { key: string; label: string; values: (number | null)[]; dashed?: boolean };
  let {
    title,
    note,
    labels,
    series,
    height = 160,
    onpick,
  }: {
    title: string;
    note?: string;
    labels: string[];
    series: Series[];
    height?: number;
    onpick?: (index: number) => void;
  } = $props();

  let width = $state(480);
  let hover = $state<number | null>(null);
  const PAD = { top: 10, right: 12, bottom: 22, left: 36 };
  const shown = $derived(series.slice(0, SERIES.length));
  const max = $derived(Math.max(1, ...shown.flatMap((s) => s.values.filter((v): v is number => v != null))));
  const yTicks = $derived(ticks(max, 4));
  const y = $derived(linear([0, yTicks[yTicks.length - 1] ?? max], [height - PAD.bottom, PAD.top]));
  const x = $derived(linear([0, Math.max(1, labels.length - 1)], [PAD.left, width - PAD.right]));
  const every = $derived(Math.max(1, Math.ceil(labels.length / Math.max(1, Math.floor((width - PAD.left) / 56)))));

  function line(values: (number | null)[]): string {
    let d = '';
    let pen = false;
    values.forEach((v, i) => {
      if (v == null) {
        pen = false;
        return;
      }
      d += `${pen ? 'L' : 'M'}${x(i).toFixed(1)},${y(v).toFixed(1)}`;
      pen = true;
    });
    return d;
  }

  function move(e: PointerEvent) {
    const r = (e.currentTarget as SVGElement).getBoundingClientRect();
    const px = e.clientX - r.left;
    const i = Math.round(((px - PAD.left) / Math.max(1, width - PAD.left - PAD.right)) * (labels.length - 1));
    hover = labels.length ? Math.min(labels.length - 1, Math.max(0, i)) : null;
  }
  function key(e: KeyboardEvent) {
    if (!labels.length) return;
    if (e.key === 'ArrowRight') hover = Math.min(labels.length - 1, (hover ?? -1) + 1);
    else if (e.key === 'ArrowLeft') hover = Math.max(0, (hover ?? labels.length) - 1);
    else if ((e.key === 'Enter' || e.key === ' ') && hover !== null && onpick) onpick(hover);
    else return;
    e.preventDefault();
  }

  const table = $derived({
    head: ['When', ...shown.map((s) => s.label)],
    rows: labels.map((l, i) => [l, ...shown.map((s) => s.values[i] ?? '–')]),
  });
  const last = (s: Series) => [...s.values].reverse().find((v) => v != null) ?? 0;
  const summary = $derived(`${title}: ${shown.map((s) => `${s.label} now ${last(s)}`).join(', ')}`);
</script>

<ChartFrame {title} {note} legend={shown.map((s, k) => ({ label: s.label, color: SERIES[k], dashed: s.dashed }))} {table}>
  <div class="plot" bind:clientWidth={width}>
    <!-- Arrow keys move the crosshair; Enter opens the list behind the point. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <svg
      {width}
      {height}
      role="application"
      aria-roledescription="chart"
      aria-label={summary}
      tabindex="0"
      onpointermove={move}
      onpointerleave={() => (hover = null)}
      onblur={() => (hover = null)}
      onkeydown={key}
      onclick={() => hover !== null && onpick?.(hover)}
      class:pickable={!!onpick}
    >
      {#each yTicks as t (t)}
        <line class="grid" x1={PAD.left} x2={width - PAD.right} y1={y(t)} y2={y(t)} />
        <text class="tick" x={PAD.left - 6} y={y(t)} dy="0.32em" text-anchor="end">{compact(t)}</text>
      {/each}
      {#each labels as l, i (i)}
        {#if (i % every === 0 && labels.length - 1 - i >= Math.ceil(every / 2) + 1) || i === labels.length - 1}
          <text class="tick" x={x(i)} y={height - 6} text-anchor={i === labels.length - 1 ? 'end' : i === 0 ? 'start' : 'middle'}>{l}</text>
        {/if}
      {/each}
      <line class="axis" x1={PAD.left} x2={width - PAD.right} y1={y(0)} y2={y(0)} />
      {#each shown as s, k (s.key)}
        <path d={line(s.values)} stroke={SERIES[k]} class="line" class:dashed={s.dashed} />
      {/each}
      {#if hover !== null}
        <line class="cross" x1={x(hover)} x2={x(hover)} y1={PAD.top} y2={height - PAD.bottom} />
        {#each shown as s, k (s.key)}
          {#if s.values[hover] != null}
            <circle cx={x(hover)} cy={y(s.values[hover] ?? 0)} r="4" fill={SERIES[k]} class="dot" />
          {/if}
        {/each}
      {/if}
    </svg>
    {#if hover !== null}
      <div class="tip" role="status" style:left="{Math.min(width - 150, Math.max(0, x(hover) - 70))}px">
        <strong>{labels[hover]}</strong>
        {#each shown as s, k (s.key)}
          <span><i style:--c={SERIES[k]}></i>{s.label}<b>{s.values[hover] ?? '–'}</b></span>
        {/each}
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
    outline: none;
  }
  svg:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: var(--radius-sm);
  }
  .pickable {
    cursor: pointer;
  }
  .grid {
    stroke: var(--grid);
  }
  .axis {
    stroke: var(--line-strong);
  }
  .tick {
    fill: var(--text-2);
    font-size: 10px;
    font-variant-numeric: tabular-nums;
  }
  .line {
    fill: none;
    stroke-width: 2;
    stroke-linejoin: round;
    stroke-linecap: round;
  }
  .line.dashed {
    stroke-dasharray: 5 4;
  }
  .cross {
    stroke: var(--line-strong);
  }
  .dot {
    stroke: var(--surface);
    stroke-width: 2;
  }
  .tip {
    position: absolute;
    top: 0;
    width: 140px;
    display: grid;
    gap: 2px;
    padding: 6px 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-raised);
    box-shadow: var(--shadow-float);
    font-size: var(--text-xs);
    pointer-events: none;
    z-index: 2;
  }
  .tip span {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-2);
  }
  .tip b {
    margin-left: auto;
    color: var(--text);
    font-variant-numeric: tabular-nums;
  }
  .tip i {
    width: 8px;
    height: 8px;
    border-radius: 2px;
    background: var(--c);
  }
</style>
