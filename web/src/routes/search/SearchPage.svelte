<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import PageHeader from '../../shell/PageHeader.svelte';
  import { navigate, route } from '../../lib/router.svelte';
  import { openRow, semanticLine } from '../../lib/search';
  import type { SearchResults } from '../../lib/types';
  import { ui } from '../../lib/ui.svelte';
  import SearchRow from './SearchRow.svelte';

  /** `/search?q=`: every group, with more, the filter chips and the same rows as ⌘K. */
  const PAGE = 5;
  let query = $state(new URLSearchParams(route.search).get('q') ?? '');
  let res = $state<SearchResults | null>(null);
  let failed = $state(false);
  let open = $state<Record<string, boolean>>({});
  let input: HTMLInputElement;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let inflight: AbortController | undefined;

  function run(q: string) {
    clearTimeout(timer);
    inflight?.abort();
    navigate(`/search${q.trim() ? `?q=${encodeURIComponent(q.trim())}` : ''}`, true);
    if (!q.trim()) {
      res = null;
      return;
    }
    timer = setTimeout(async () => {
      const ctl = new AbortController();
      inflight = ctl;
      try {
        res = await api.search(q, 50, ctl.signal);
        failed = false;
        open = {};
      } catch (e) {
        if ((e as Error).name !== 'AbortError') failed = true;
      }
    }, 80);
  }

  function removeToken(token: string) {
    query = query.replace(token, '').replace(/\s+/g, ' ').trim();
    run(query);
  }

  const terms = $derived(res ? [...res.parsed.terms, ...res.parsed.phrases.flat()] : []);

  onMount(() => {
    ui.search = input;
    if (query) run(query);
    return () => {
      if (ui.search === input) ui.search = null;
      clearTimeout(timer);
      inflight?.abort();
    };
  });
</script>

<main class="page" data-page="search">
  <PageHeader title="Search" icon="search" />
  <div class="wrap">
    <input
      bind:this={input}
      bind:value={query}
      oninput={() => run(query)}
      class="input q"
      placeholder="A word you said, ITEM-n, #PR, a person"
      aria-label="Search"
      autocomplete="off"
      spellcheck="false"
      enterkeyhint="search"
    />
    {#if res?.parsed.chips.length}
      <div class="chips" aria-label="Filters">
        {#each res.parsed.chips as c (c.token + c.kind)}
          <button class="chip" onclick={() => removeToken(c.token)} title="Remove">{c.kind}: {c.label} ×</button>
        {/each}
      </div>
    {/if}
    {#if failed}
      <p class="note">Search is unavailable: is loom serve running?</p>
    {:else if res && res.total === 0}
      <p class="note">
        No matches for "{res.query}".
        {#if res.suggestion}<button class="link" onclick={() => { query = res!.suggestion!; run(query); }}>Did you mean <i>{res.suggestion}</i>?</button>{/if}
        {#if res.relax}<button class="link" onclick={() => removeToken(res!.relax!.token)}>Remove {res.relax.kind}:{res.relax.label}</button>{/if}
      </p>
    {:else if res}
      {#if res.top}
        <section aria-label="Top hit">
          <ul>
            <li><button class="row" onclick={() => openRow(res!.top!, terms)}><SearchRow row={res.top} top /></button></li>
          </ul>
        </section>
      {/if}
      {#each res.groups as g (g.group)}
        <section aria-label={g.label}>
          <h2>{g.label} <span class="count">{g.total}</span></h2>
          <ul>
            {#each (open[g.group] ? g.rows : g.rows.slice(0, PAGE + 1)).filter((r) => r.id !== res?.top?.id).slice(0, open[g.group] ? undefined : PAGE) as r (r.id)}
              <li><button class="row" onclick={() => openRow(r, terms)}><SearchRow row={r} /></button></li>
            {/each}
          </ul>
          {#if !open[g.group] && g.rows.length > PAGE}
            <button class="link more" onclick={() => (open = { ...open, [g.group]: true })}>{g.rows.length - PAGE} more</button>
          {/if}
        </section>
      {/each}
      <p class="note">{res.total} results{semanticLine(res.index) ? ` · ${semanticLine(res.index)}` : ''}{res.index.lag_s !== null && res.index.lag_s > 120 ? ` · index ${Math.round(res.index.lag_s / 60)} min behind` : ''}</p>
    {/if}
  </div>
</main>

<style>
  .wrap {
    max-width: 760px;
    padding: var(--s4);
  }
  .q {
    width: 100%;
    height: 36px;
    font-size: 15px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1);
    margin-top: var(--s2);
  }
  .chip {
    padding: 1px 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius-pill);
    background: none;
    color: var(--text-2);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  section {
    margin-top: var(--s4);
  }
  h2 {
    margin: 0 0 var(--s1);
    padding: 0 8px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-2);
  }
  .count {
    color: var(--text-3);
    font-weight: 400;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .row {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    width: 100%;
    min-height: 52px;
    padding: 7px 8px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .row:hover,
  .row:focus-visible {
    background: var(--surface-hover);
  }
  .note {
    margin: var(--s4) 8px 0;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .link {
    margin-left: var(--s2);
    border: 0;
    padding: 0;
    background: none;
    color: var(--text-2);
    font: inherit;
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
  }
  .more {
    margin: var(--s1) 8px 0;
    font-size: var(--text-sm);
  }
  @media (max-width: 720px) {
    .wrap {
      padding: var(--s3);
    }
    .row {
      min-height: 56px;
    }
  }
</style>
