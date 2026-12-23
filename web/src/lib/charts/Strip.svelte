<script lang="ts">
  import ChartFrame from './ChartFrame.svelte';
  import { duration, durationTicks, linear } from './scale';

  /** LOOM-574: aging work in progress: one row per stage, one dot per open item at its age, against the 50th and
   *  85th percentile of how long finished items took. A dot past the 85% line is old for its kind of work; a dot
   *  opens its item (`onpick`). */
  type Item = { id: string; label: string; hours: number };
  type Row = { key: string; label: string; items: Item[] };
  let {
    title,
    note,
    rows,
    p50 = null,
    p85 = null,
    onpick,
  }: {
    title: string;
    note?: string;
    rows: Row[];
    p50?: number | null;
    p85?: number | null;
    onpick?: (id: string) => void;
  } = $props();

  let width = $state(480);
  let hover = $state<Item | null>(null);
  const ROW = 36;
  const PAD = { top: 18, right: 12, bottom: 22, left: 92 };
  const height = $derived(PAD.top + PAD.bottom + ROW * Math.max(1, rows.length));
  const max = $derived(Math.max(1, p85 ?? 0, ...rows.flatMap((r) => r.items.map((i) => i.hours))));
  const xTicks = $derived(durationTicks(max, Math.max(2, Math.floor((width - PAD.left) / 90))));
  const top = $derived(xTicks[xTicks.length - 1] ?? max);
  /** 3% of air left of zero, so an item that just started does not sit on the axis. */
  const x = $derived(linear([-top * 0.03, top], [PAD.left, width - PAD.right]));
  /** Dots at the same age in a row spread up and down a little, so none hides another. */
  function jitter(items: Item[], i: number): number {
    const near = items.slice(0, i).filter((o) => Math.abs(x(o.hours) - x(items[i].hours)) < 8).length;
    return near === 0 ? 0 : (near % 2 ? -1 : 1) * 4 * Math.ceil(near / 2);
  }
  const table = $derived({
    head: ['Item', 'Stage', 'Age'],
    rows: rows
      .flatMap((r) => r.items.map((i) => ({ r, i })))
      .sort((a, b) => b.i.hours - a.i.hours)
      .map(({ r, i }) => [`${i.id} ${i.label}`, r.label, duration(i.hours)]),
  });
  const old = $derived(p85 == null ? 0 : rows.reduce((n, r) => n + r.items.filter((i) => i.hours > (p85 ?? 0)).length, 0));
  const summary = $derived(
    `${title}: ${rows.reduce((n, r) => n + r.items.length, 0)} open items${p85 != null ? `, ${old} older than 85% of finished items took` : ''}`,
  );
</script>

<ChartFrame
  {title}
  {note}
  {table}
  legend={[
    { label: 'Younger than 85% of finished items', color: 'var(--series-1)' },
    { label: 'Older', color: 'var(--series-1)', hollow: true },
  ]}
>
  <div class="plot" bind:clientWidth={width}>
    <svg {width} {height} role="img" aria-label={summary}>
      {#each xTicks as t (t)}
        <line class="grid" x1={x(t)} x2={x(t)} y1={PAD.top} y2={height - PAD.bottom} />
        <text class="tick" x={x(t)} y={height - 6} text-anchor="middle">{duration(t)}</text>
      {/each}
      {#each rows as r, ri (r.key)}
        {@const cy = PAD.top + ROW * ri + ROW / 2}
        <text class="row" x={PAD.left - 8} y={cy} dy="0.32em" text-anchor="end">{r.label}</text>
        <line class="lane" x1={PAD.left} x2={width - PAD.right} y1={cy} y2={cy} />
        {#each r.items as it, ii (it.id)}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex (tabindex is set only with role="button") -->
          <g
            class="pt"
            class:old={p85 != null && it.hours > p85}
            role={onpick ? 'button' : 'presentation'}
            tabindex={onpick ? 0 : undefined}
            aria-label="{it.id} {it.label}: {duration(it.hours)} in {r.label}"
            onmouseenter={() => (hover = it)}
            onmouseleave={() => (hover = null)}
            onfocus={() => (hover = it)}
            onblur={() => (hover = null)}
            onclick={() => onpick?.(it.id)}
            onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), onpick?.(it.id))}
          >
            <circle class="hit" cx={x(it.hours)} cy={cy + jitter(r.items, ii)} r="8" />
            <circle class="dot" cx={x(it.hours)} cy={cy + jitter(r.items, ii)} r="4" />
          </g>
        {/each}
      {/each}
      {#each [{ q: p50, name: '50%' }, { q: p85, name: '85%' }] as ref (ref.name)}
        {#if ref.q != null}
          <line class="ref" x1={x(ref.q)} x2={x(ref.q)} y1={PAD.top} y2={height - PAD.bottom} />
          <text class="ref-label" x={x(ref.q)} y={PAD.top - 6} text-anchor="middle">{ref.name}</text>
        {/if}
      {/each}
    </svg>
    {#if hover}
      <div class="tip" role="status" style:left="{Math.min(width - 200, Math.max(0, x(hover.hours) - 90))}px">
        <strong>{hover.id}</strong>
        <span class="t">{hover.label}</span>
        <span>Open for <b>{duration(hover.hours)}</b></span>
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
  .lane {
    stroke: var(--grid);
  }
  .tick,
  .ref-label {
    fill: var(--text-2);
    font-size: 10px;
    font-variant-numeric: tabular-nums;
  }
  .row {
    fill: var(--text);
    font-size: 11px;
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
  .pt.old .dot {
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
