<script lang="ts">
  import { clock } from '../../lib/clock.svelte';
  import { ago, human, lower, safeUrl } from '../../lib/format';
  import type { Pr } from '../../lib/types';
  import { repoName } from './words';

  let { pr, author = false }: { pr: Pr; author?: boolean } = $props();

  const ciTone = $derived(pr.ci === 'failure' ? 'critical' : pr.ci === 'pending' ? 'warning' : pr.ci === 'success' ? 'ok' : '');
  const reviewTone = $derived(pr.review === 'approved' ? 'ok' : pr.review === 'changes_requested' ? 'warning' : '');
  const behind = $derived(pr.detail?.merge_state === 'behind' || pr.detail?.mergeable === 'conflicting');
</script>

<li class="pr" data-pr={pr.url}>
  <a class="name" href={safeUrl(pr.url)} target="_blank" rel="noopener noreferrer" title={pr.title ?? ''}>
    <span class="mono">{repoName(pr.repo)}#{pr.number}</span>
    <span class="title">{pr.title ?? ''}</span>
  </a>
  <span class="facts">
    <span class="fact">{human(pr.state)}{pr.base ? ` → ${pr.base}` : ''}</span>
    {#if pr.ci !== 'none'}<span class="fact {ciTone}">CI {lower(pr.ci)}</span>{/if}
    {#if pr.review !== 'none'}<span class="fact {reviewTone}">{lower(pr.review)}</span>{/if}
    {#if behind}<span class="fact warning">{pr.detail?.mergeable === 'conflicting' ? 'conflicts' : 'behind base'}</span>{/if}
    {#if author && pr.author_id}<span class="fact muted">by {pr.author_id}</span>{/if}
    <span class="muted age" title={pr.detail?.updated_at ?? pr.opened_at ?? ''}>{ago(pr.detail?.updated_at ?? pr.opened_at, clock.now)}</span>
  </span>
</li>

<style>
  .pr {
    display: grid;
    gap: 2px;
    padding: 6px 8px;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
    background: var(--card);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .name {
    display: flex;
    gap: 6px;
    min-width: 0;
    color: var(--fg);
  }
  .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 8px;
    align-items: center;
  }
  .fact {
    color: var(--muted);
  }
  .fact.ok {
    color: var(--success-ink);
  }
  .fact.warning {
    color: var(--warning-ink);
  }
  .fact.critical {
    color: var(--critical-ink);
  }
  .age {
    margin-left: auto;
  }
</style>
