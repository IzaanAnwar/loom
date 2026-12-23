<script lang="ts">
  /** LOOM-574: a limit and how much of it is in use (builders, heavy runs, memory): a bar, the numbers, and a word for
   *  its state, so the state never rests on colour alone. */
  let {
    label,
    used,
    limit,
    unit = '',
    warnAt = 0.8,
  }: { label: string; used: number; limit: number; unit?: string; warnAt?: number } = $props();
  const share = $derived(limit > 0 ? used / limit : 0);
  const state = $derived(share > 1 ? 'over' : share >= 1 ? 'full' : share >= warnAt ? 'near' : 'ok');
  const word = $derived({ over: 'over the limit', full: 'at the limit', near: 'near the limit', ok: 'room left' }[state]);
</script>

<div class="meter {state}" role="meter" aria-label={label} aria-valuemin="0" aria-valuemax={limit} aria-valuenow={used} aria-valuetext="{used} of {limit}{unit}, {word}">
  <div class="head">
    <span class="label">{label}</span>
    <span class="num"><b>{used}</b> / {limit}{unit}</span>
  </div>
  <div class="track"><div class="fill" style:width="{Math.min(100, share * 100)}%"></div></div>
  <span class="word">{word}</span>
</div>

<style>
  .meter {
    display: grid;
    gap: 4px;
    min-width: 0;
  }
  .head {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    font-size: var(--text-sm);
  }
  .label {
    color: var(--text);
    font-weight: 500;
  }
  .num {
    margin-left: auto;
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
  }
  .num b {
    color: var(--text);
    font-weight: 600;
  }
  .track {
    height: 6px;
    border-radius: 3px;
    background: var(--grid);
    overflow: hidden;
  }
  .fill {
    height: 100%;
    border-radius: 3px;
    background: var(--series-1);
  }
  .near .fill {
    background: var(--amber);
  }
  .full .fill,
  .over .fill {
    background: var(--red);
  }
  .word {
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .near .word {
    color: var(--amber-ink);
  }
  .full .word,
  .over .word {
    color: var(--red-ink);
  }
</style>
