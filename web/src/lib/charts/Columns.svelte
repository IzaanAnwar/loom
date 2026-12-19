<script lang="ts">
  import ChartFrame from './ChartFrame.svelte';
  import { SERIES, compact, linear, ticks } from './scale';

  /** LOOM-574: columns per period (weeks, days), one or up to three series side by side or stacked. Hovering a
   *  column shows its numbers; clicking it (or Enter on it) asks for the list behind it (`onpick`). */
  type Series = { key: string; label: string; values: number[] };
  let {
    title,
    note,
    labels,
    series,
    stacked = false,
    height = 160,
    onpick,
    actions,
  }: {
    title: string;
    note?: string;
    labels: string[];
    series: Series[];
    stacked?: boolean;
    height?: number;
    onpick?: (index: number, key: string | null) => void;
    /** Controls shown in the chart's caption (a switch of what the columns count). */
    actions?: import('svelte').Snippet;
  } = $props();

  let width = $state(480);
  let hover = $state<number | null>(null);
  const PAD = { top: 8, right: 12, bottom: 22, left: 36 };
  const shown = $derived(series.slice(0, SERIES.length));
  const totals = $derived(labels.map((_, i) => shown.reduce((s, x) => s + (x.values[i] ?? 0), 0)));
  const max = $derived(Math.max(1, ...(stacked ? totals : shown.flatMap((s) => s.values))));
  /** Counts: whole-number ticks only. */
  const yTicks = $derived(ticks(max, 4, 0, shown.every((s) => s.values.every((v) => Number.isInteger(v)))));
  const y = $derived(linear([0, yTicks[yTicks.length - 1] ?? max], [height - PAD.bottom, PAD.top]));
  const band = $derived((width - PAD.left - PAD.right) / Math.max(1, labels.length));
  const barW = $derived(Math.min(stacked || shown.length > 1 ? 24 : 12, Math.max(3, (band * 0.7) / (stacked ? 1 : shown.length))));
  /** Every nth label, so they never collide. */
  const every = $derived(Math.max(1, Math.ceil(labels.length / Math.max(1, Math.floor((width - PAD.left) / 52)))));

  type Rect = { x: number; y: number; w: number; h: number; color: string; key: string; v: number };
  const rects = $derived.by(() => {
    const out: Rect[][] = [];
    labels.forEach((_, i) => {
      const x0 = PAD.left + band * i + (band - (stacked ? barW : barW * shown.length + 2 * (shown.length - 1))) / 2;
      const col: Rect[] = [];
      let base = 0;
      shown.forEach((s, k) => {
        const v = s.values[i] ?? 0;
        if (stacked) {
          const top = y(base + v);
          const bottom = y(base);
          // A 2px surface gap between stacked segments.
          const h = Math.max(0, bottom - top - (base > 0 ? 2 : 0));
          if (v > 0) col.push({ x: x0, y: top, w: barW, h, color: SERIES[k], key: s.key, v });
          base += v;
        } else {
          const top = y(v);
          col.push({ x: x0 + k * (barW + 2), y: top, w: barW, h: Math.max(0, y(0) - top), color: SERIES[k], key: s.key, v });
        }
      });
      out.push(col);
    });
    return out;
  });

  /** A column with a 4px rounded top and a square base. */
  function path(r: Rect, top: boolean): string {
    if (r.h <= 0) return '';
    const rad = top ? Math.min(4, r.w / 2, r.h) : 0;
    return `M${r.x},${r.y + r.h}V${r.y + rad}Q${r.x},${r.y} ${r.x + rad},${r.y}H${r.x + r.w - rad}Q${r.x + r.w},${r.y} ${r.x + r.w},${r.y + rad}V${r.y + r.h}Z`;
  }

  const table = $derived({
    head: ['Period', ...shown.map((s) => s.label), ...(shown.length > 1 ? ['Total'] : [])],
    rows: labels.map((l, i) => [l, ...shown.map((s) => s.values[i] ?? 0), ...(shown.length > 1 ? [totals[i]] : [])]),
  });
  const summary = $derived(
    `${title}: ${labels.length} periods; ${shown.map((s) => `${s.label} ${s.values.reduce((a, b) => a + b, 0)} in all`).join(', ')}`,
  );
  function key(e: KeyboardEvent, i: number) {
    if ((e.key === 'Enter' || e.key === ' ') && onpick) {
      e.preventDefault();
      onpick(i, null);
    }
  }
</script>

<ChartFrame {title} {note} legend={shown.map((s, k) => ({ label: s.label, color: SERIES[k] }))} {table} {actions}>
  <div class="plot" bind:clientWidth={width}>
    <svg {width} {height} role="img" aria-label={summary}>
      {#each yTicks as t (t)}
        <line class="grid" x1={PAD.left} x2={width - PAD.right} y1={y(t)} y2={y(t)} />
        <text class="tick" x={PAD.left - 6} y={y(t)} dy="0.32em" text-anchor="end">{compact(t)}</text>
      {/each}
      {#each labels as l, i (i)}
        {#if (labels.length - 1 - i) % every === 0}
          <text class="tick" x={PAD.left + band * i + band / 2} y={height - 6} text-anchor="middle">{l}</text>
        {/if}
      {/each}
      {#each rects as col, i (i)}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (tabindex is set only with role="button") -->
        <g
          class="col"
          class:on={hover === i}
          role={onpick ? 'button' : 'presentation'}
          tabindex={onpick ? 0 : undefined}
          aria-label={`${labels[i]}: ${shown.map((s) => `${s.label} ${s.values[i] ?? 0}`).join(', ')}`}
          onmouseenter={() => (hover = i)}
          onmouseleave={() => (hover = null)}
          onfocus={() => (hover = i)}
          onblur={() => (hover = null)}
          onclick={() => onpick?.(i, null)}
          onkeydown={(e) => key(e, i)}
        >
          <rect class="hit" x={PAD.left + band * i} y={PAD.top} width={band} height={height - PAD.top - PAD.bottom} />
          {#each col as r, k (r.key)}
            <path d={path(r, !stacked || k === col.length - 1)} fill={r.color} />
          {/each}
        </g>
      {/each}
      <line class="axis" x1={PAD.left} x2={width - PAD.right} y1={y(0)} y2={y(0)} />
    </svg>
    {#if hover !== null}
      <div class="tip" role="status" style:left="{Math.min(width - 150, Math.max(0, PAD.left + band * hover + band / 2 - 70))}px">
        <strong>{labels[hover]}</strong>
        {#each shown as s, k (s.key)}
          <span><i style:--c={SERIES[k]}></i>{s.label}<b>{s.values[hover] ?? 0}</b></span>
        {/each}
        {#if onpick}<em>Click for the list</em>{/if}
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
    stroke-width: 1;
  }
  .axis {
    stroke: var(--line-strong);
  }
  .tick {
    fill: var(--text-2);
    font-size: 10px;
    font-variant-numeric: tabular-nums;
  }
  .hit {
    fill: transparent;
  }
  .col {
    cursor: pointer;
    outline: none;
  }
  .col[role='presentation'] {
    cursor: default;
  }
  .col.on .hit {
    fill: var(--surface-hover);
  }
  .col:focus-visible .hit {
    stroke: var(--accent);
    stroke-width: 1.5;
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
    color: var(--text);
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
  .tip em {
    color: var(--text-3);
    font-style: normal;
  }
</style>
