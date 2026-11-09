<script lang="ts">
  /** One series per week as thin columns on a shared baseline; hover or focus a column and the caption below gives
   *  its week and value, so nothing floats over the card's title. */
  let { weeks, label, format = (n: number) => String(n) }: { weeks: { start: string; value: number }[]; label: string; format?: (n: number) => string } =
    $props();

  const max = $derived(Math.max(1, ...weeks.map((w) => w.value)));
  const H = 64;
  const day = (ts: string) => new Date(ts).toLocaleDateString([], { day: 'numeric', month: 'short' });
  const last = $derived(weeks[weeks.length - 1]);
  let hover = $state<number | null>(null);
</script>

<figure class="wb" aria-label={label}>
  <div class="cols" role="group" aria-label={label} style:--h="{H}px" onmouseleave={() => (hover = null)}>
    {#each weeks as w, i (w.start)}
      <div
        class="col"
        role="img"
        tabindex="-1"
        aria-label="Week of {day(w.start)}: {format(w.value)}"
        onmouseenter={() => (hover = i)}
        onfocus={() => (hover = i)}
        onblur={() => (hover = null)}
      >
        <span class="bar" class:on={hover === i} style:height="{w.value ? Math.max(2, (H * w.value) / max) : 0}px"></span>
      </div>
    {/each}
  </div>
  <figcaption aria-live="polite">
    {#if hover !== null && weeks[hover]}
      <span>week of {day(weeks[hover].start)} <strong>{format(weeks[hover].value)}</strong></span>
    {:else}
      <span>{weeks.length ? day(weeks[0].start) : ''}</span>
    {/if}
    <span class="grow"></span>
    {#if last}<span>this week <strong>{format(last.value)}</strong></span>{/if}
  </figcaption>
</figure>

<style>
  .wb {
    margin: 0;
    display: grid;
    gap: 6px;
  }
  .cols {
    position: relative;
    display: flex;
    align-items: flex-end;
    gap: 3px;
    height: var(--h);
    border-bottom: 1px solid var(--line);
  }
  .col {
    position: relative;
    flex: 1;
    display: flex;
    align-items: flex-end;
    justify-content: center;
    height: 100%;
    outline: none;
  }
  .bar {
    width: min(100%, 14px);
    border-radius: 3px 3px 0 0;
    background: var(--accent);
    opacity: 0.75;
    transition:
      opacity var(--fast) var(--ease),
      height var(--slow) var(--ease);
  }
  .bar.on,
  .col:focus-visible .bar {
    opacity: 1;
  }
  figcaption {
    display: flex;
    gap: var(--s2);
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  figcaption strong {
    color: var(--text);
    font-weight: 600;
  }
  .grow {
    flex: 1;
  }
</style>
