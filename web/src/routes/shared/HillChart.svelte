<script lang="ts">
  import type { Hill } from '../../lib/types';
  import { link, workPath } from '../../lib/router.svelte';

  /** CER-493: epics on a hill, from facts. Left is still working out what to build, right is building what is known.
   * The curve and the dots come from the same function, each dot is numbered and listed by title, and a stuck dot is
   * ringed and says so in words. `compact` is one epic's line on its own page. */
  let { hills, compact = false }: { hills: Hill[]; compact?: boolean } = $props();
  const W = 200;
  const H = $derived(compact ? 44 : 70);
  const top = 8;
  const base = $derived(H - 12);
  const y = (x: number) => base - (base - top) * Math.sin((Math.PI * x) / 100);
  const curve = $derived(
    Array.from({ length: 51 }, (_, i) => i * 2)
      .map((x, i) => `${i ? 'L' : 'M'}${(x * W) / 100},${y(x).toFixed(2)}`)
      .join(' '),
  );
  const pct = (x: number) => Math.round(x);
  // Dots at the same spot step aside so each number stays readable.
  const xs = $derived.by(() => {
    const seen: number[] = [];
    return hills.map((h) => {
      let x = (h.x * W) / 100;
      while (seen.some((s) => Math.abs(s - x) < 8)) x += 9;
      seen.push(x);
      return x;
    });
  });
  const yAt = (px: number) => y((px * 100) / W);
  const stuckFor = (h: Hill) => (h.since ? Math.max(1, Math.round((Date.now() - Date.parse(h.since)) / 86_400_000)) : 0);
</script>

{#if hills.length}
  <figure class="hill" class:compact>
    <svg viewBox="-10 0 220 {H}" role="img" aria-label="Hill chart of {hills.length} epic{hills.length === 1 ? '' : 's'}">
      <path d={curve} class="curve" />
      <line x1={W / 2} y1={top - 4} x2={W / 2} y2={base + 2} class="mid" />
      {#each hills as h, n (h.work_id)}
        <g class:stuck={h.stuck}>
          {#if h.stuck}<circle cx={xs[n]} cy={yAt(xs[n])} r="7" class="ring" />{/if}
          <circle cx={xs[n]} cy={yAt(xs[n])} r="4.5" class="dot"><title>{h.title}: {pct(h.x)} of 100{h.stuck ? `, not moved for ${stuckFor(h)} days` : ''}</title></circle>
          {#if !compact}<text x={xs[n]} y={yAt(xs[n]) + 2} class="num" text-anchor="middle">{n + 1}</text>{/if}
        </g>
      {/each}
      <text x="0" y={H - 2} class="label">working out what to build</text>
      <text x={W} y={H - 2} class="label" text-anchor="end">building what is known</text>
    </svg>
    {#if !compact}
      <figcaption>
        <ol>
          {#each hills as h (h.work_id)}
            <li class:stuck={h.stuck}>
              <a href={workPath(h.work_id)} onclick={link}>{h.title}</a>
              <span class="muted">{`${pct(h.x)} of 100${h.children ? ` · ${h.shipped} of ${h.children} shipped` : ''}`}</span>
              {#if h.stuck}<span class="flag">⚠ stuck {stuckFor(h)}d</span>{/if}
            </li>
          {/each}
        </ol>
      </figcaption>
    {:else if hills[0].stuck}
      <figcaption><span class="flag">⚠ not moved for {stuckFor(hills[0])} days</span></figcaption>
    {/if}
  </figure>
{/if}

<style>
  .hill {
    margin: 8px 0;
    max-width: 560px;
    min-width: 0;
  }
  svg {
    display: block;
    width: 100%;
    height: auto;
    max-height: 140px;
  }
  .compact svg {
    max-height: 72px;
  }
  .curve {
    fill: none;
    stroke: var(--text-3);
    stroke-width: 1.5;
  }
  .mid {
    stroke: var(--text-3);
    stroke-dasharray: 2 3;
  }
  .dot {
    fill: var(--accent);
  }
  .stuck .dot {
    fill: var(--warning-ink);
  }
  .ring {
    fill: none;
    stroke: var(--warning-ink);
    stroke-width: 1.5;
  }
  .num {
    font-size: 5.5px;
    font-weight: 700;
    fill: var(--surface);
    pointer-events: none;
  }
  .label {
    font-size: 6.5px;
    fill: var(--text-2);
  }
  figcaption {
    font-size: var(--text-sm);
  }
  ol {
    margin: 6px 0 0;
    padding-left: 1.6em;
    display: grid;
    gap: 2px;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 8px;
  }
  .flag {
    color: var(--warning-ink);
    font-weight: 600;
  }
</style>
