<script lang="ts">
  import { safeUrl } from '../../lib/format';
  import type { ItemFacts } from '../../lib/types';

  /** CER-493: what the item touched and who did it, each part folded behind a one-line summary. */
  let { facts }: { facts: ItemFacts } = $props();
  const fresh = $derived(
    facts.stale_hours != null ? `stale: no fact for ${facts.stale_hours}h` : facts.last_fact_at ? `last fact ${facts.last_fact_at.slice(0, 16).replace('T', ' ')}` : 'no fact yet',
  );
</script>

<section class="sec facts" aria-label="Facts">
  <p class="muted fresh" class:stale={facts.stale_hours != null}>{fresh}</p>
  {#if facts.jira}<p>Jira: <a href={safeUrl(facts.jira.url)} target="_blank" rel="noopener noreferrer">{facts.jira.key}</a></p>{/if}
  <details>
    <summary>{facts.commits.length} commits</summary>
    <ul>{#each facts.commits as c (c.repo + c.sha)}<li><span class="mono">{c.repo} {c.sha.slice(0, 8)}</span> {c.message} <span class="muted">{c.by ?? ''}</span></li>{/each}</ul>
  </details>
  <details>
    <summary>{facts.files.length} files · areas: {facts.areas.join(', ') || 'none'}</summary>
    <ul>{#each facts.files as f (f)}<li class="mono">{f}</li>{/each}</ul>
  </details>
  <details>
    <summary>{facts.overlaps.length} overlaps</summary>
    <ul>{#each facts.overlaps as o (o.a.branch + o.b.branch)}<li>{o.repo}: {o.a.branch} × {o.b.branch}: {o.files.join(', ')}</li>{/each}</ul>
  </details>
  <details>
    <summary>{facts.mistakes.length} mistakes</summary>
    <ul>{#each facts.mistakes as m (m.id)}<li><span class="mono">{m.id}</span> {m.kind} · {m.outcome}</li>{/each}</ul>
  </details>
  <details>
    <summary>{facts.room.length} room messages</summary>
    <ul>{#each facts.room as m (m.id)}<li><span class="mono">{m.id}</span> {m.from_name ?? ''}: {m.text}</li>{/each}</ul>
  </details>
</section>

<style>
  .facts ul {
    list-style: none;
    padding: 0;
    margin: 6px 0;
    overflow-wrap: anywhere;
  }
  .fresh.stale {
    color: var(--warning);
  }
</style>
