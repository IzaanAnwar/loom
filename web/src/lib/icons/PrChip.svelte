<script lang="ts">
  import type { CiState, PrReview, PrState } from '../types';
  import { prName, safeUrl } from '../format';
  import Icon from './Icon.svelte';
  import CheckIcon from './CheckIcon.svelte';

  /** A PR as its state glyph, number and check state; the title says it all in words. */
  let {
    url,
    number,
    state,
    ci,
    review,
    compact = false,
  }: { url: string; number: number; state: PrState; ci: CiState; review: PrReview; compact?: boolean } = $props();

  const REVIEW: Record<PrReview, string> = {
    none: 'no review',
    requested: 'review requested',
    approved: 'approved',
    changes_requested: 'changes requested',
    commented: 'commented',
  };
  const STATE: Record<PrState, string> = { draft: 'draft', open: 'open', merged: 'merged', closed: 'closed' };
  const title = $derived(`${prName(url)}: ${STATE[state]} · checks ${ci === 'none' ? 'none' : ci} · ${REVIEW[review]}`);
</script>

<a
  class="pr {state}"
  href={safeUrl(url)}
  target="_blank"
  rel="noopener noreferrer"
  {title}
  aria-label={title}
  onclick={(e) => e.stopPropagation()}
>
  <span class="glyph"><Icon name={state === 'merged' ? 'merged' : 'pr'} size={13} /></span>
  <span class="n">#{number}</span>
  {#if ci !== 'none' && state !== 'merged' && state !== 'closed'}<CheckIcon state={ci} size={12} />{/if}
  {#if !compact && review === 'approved'}<span class="rv ok">approved</span>{/if}
  {#if !compact && review === 'changes_requested'}<span class="rv warn">changes</span>{/if}
</a>

<style>
  .pr {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    height: 20px;
    padding: 0 5px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-xs);
    font-weight: 500;
    font-variant-numeric: tabular-nums;
    background: var(--surface);
    transition: border-color var(--fast) var(--ease);
  }
  .pr:hover {
    text-decoration: none;
    border-color: var(--line-strong);
    color: var(--text);
  }
  .glyph {
    display: inline-flex;
  }
  .open .glyph {
    color: var(--green);
  }
  .draft .glyph,
  .closed .glyph {
    color: var(--text-3);
  }
  .merged .glyph {
    color: var(--violet);
  }
  .closed .glyph {
    color: var(--red);
  }
  .rv {
    margin-left: 2px;
  }
  .rv.ok {
    color: var(--green-ink);
  }
  .rv.warn {
    color: var(--amber-ink);
  }
</style>
