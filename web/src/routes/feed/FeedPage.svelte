<script lang="ts">
  import { onMount } from 'svelte';
  import { live } from '../../lib/live.svelte';
  import { navigate, route } from '../../lib/router.svelte';
  import { FEED_KINDS, type Feed, type FeedKind } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import FeedList from './FeedList.svelte';

  /** Every commit, PR, CI run, deploy, release, stage change, evidence and decision, newest first, live. The
   *  filters live in the URL, so a filtered feed is a link. */
  onMount(() => void live.start());

  const KIND_LABEL: Record<FeedKind, string> = {
    push: 'Commits',
    pr: 'PRs',
    ci: 'CI',
    deploy: 'Prod deploys',
    release: 'Releases',
    stage: 'Stages',
    evidence: 'Evidence',
    decision: 'Decisions',
    room: 'Room',
  };
  const KEYS = ['work', 'repo', 'person', 'session', 'kind'] as const;

  const filter = $derived.by(() => {
    const q = new URLSearchParams(route.search);
    const out: Record<string, string> = {};
    for (const k of KEYS) {
      const v = q.get(k)?.trim();
      if (v) out[k] = v;
    }
    return out;
  });
  let options = $state<Feed['filters'] | null>(null);
  let work = $derived(filter.work ?? '');

  function set(k: (typeof KEYS)[number], v: string) {
    const next: Record<string, string> = { ...filter, [k]: v };
    const s = KEYS.filter((key) => next[key]).map((key) => `${key}=${encodeURIComponent(next[key])}`).join('&');
    navigate(`/feed${s ? `?${s}` : ''}`, true);
  }
  const active = $derived(Object.keys(filter).length);
  const repos = $derived(options?.repos ?? (filter.repo ? [filter.repo] : []));
</script>

<main class="page" data-page="feed">
  <PageHeader title="Feed" icon="list" sub="commits, PRs, CI, deploys and releases as they happen">
    <span class="live {live.connected ? 'up' : 'down'}" role="status"><span class="dot"></span>{live.connected ? 'Live' : 'Reconnecting'}</span>
  </PageHeader>

  <div class="body">
    <form class="filters" aria-label="Filter the feed" onsubmit={(e) => (e.preventDefault(), set('work', work.trim().toUpperCase()))}>
      <label>
        <span>Item</span>
        <input type="search" placeholder="ITEM-198" bind:value={work} onchange={() => set('work', work.trim().toUpperCase())} />
      </label>
      <label>
        <span>Repo</span>
        <select value={filter.repo ?? ''} onchange={(e) => set('repo', e.currentTarget.value)}>
          <option value="">All repos</option>
          {#each repos as r (r)}<option value={r}>{r}</option>{/each}
        </select>
      </label>
      <label>
        <span>Person</span>
        <select value={filter.person ?? ''} onchange={(e) => set('person', e.currentTarget.value)}>
          <option value="">Everyone</option>
          {#each options?.people ?? [] as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
        </select>
      </label>
      <label>
        <span>Session</span>
        <select value={filter.session ?? ''} onchange={(e) => set('session', e.currentTarget.value)}>
          <option value="">Any session</option>
          {#each options?.sessions ?? [] as s (s.id)}<option value={s.id}>{s.name}</option>{/each}
        </select>
      </label>
      <label>
        <span>Kind</span>
        <select value={filter.kind ?? ''} onchange={(e) => set('kind', e.currentTarget.value)}>
          <option value="">Everything</option>
          {#each FEED_KINDS as k (k)}<option value={k}>{KIND_LABEL[k]}</option>{/each}
        </select>
      </label>
      {#if active}
        <button type="button" class="btn ghost small clear" onclick={() => navigate('/feed', true)}>Clear {active === 1 ? 'filter' : `${active} filters`}</button>
      {/if}
    </form>

    <FeedList {filter} onload={(f) => (options = f.filters)} />
  </div>
</main>

<style>
  .page {
    display: flex;
    flex-direction: column;
    min-height: 100%;
  }
  .body {
    display: grid;
    align-content: start;
    gap: var(--s4);
    padding: var(--s4) var(--s6) var(--s8);
    max-width: 1100px;
    min-width: 0;
  }
  .live {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-sm);
    font-weight: 500;
  }
  .live .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: currentColor;
  }
  .live.up {
    color: var(--green-ink);
  }
  .live.down {
    color: var(--amber-ink);
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--s3);
    min-width: 0;
  }
  label {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  label span {
    color: var(--text-2);
    font-size: var(--text-xs);
    font-weight: 500;
  }
  input,
  select {
    height: var(--control);
    min-width: 120px;
    max-width: 100%;
    padding: 0 var(--s2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
  }
  input {
    width: 120px;
  }
  .clear {
    height: var(--control);
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .filters {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: var(--s2);
    }
    input,
    select {
      width: 100%;
      min-width: 0;
      height: 40px;
    }
    .clear {
      grid-column: 1 / -1;
      height: 40px;
    }
  }
</style>
