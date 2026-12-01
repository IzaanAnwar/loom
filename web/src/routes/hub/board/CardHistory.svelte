<script lang="ts">
  import type { Card, HistoryEntry } from '../../../lib/hub-types';
  import Icon, { type IconName } from '../../../lib/icons/Icon.svelte';
  import { safeUrl } from '../../../lib/format';
  import { day, hub, prose } from '../hub.svelte';

  /** Everything that happened to a card, newest first and grouped by day: what people did on the hub and what the
   *  laptops' facts say (stage moves, PRs, reviews, CI, releases, Jira). `history` is the whole of it once the
   *  card's story is read; until then the board's newest lines. */
  let { card, history }: { card: Card; history: HistoryEntry[] } = $props();

  const FIRST = 30;
  const ICON: Record<HistoryEntry['kind'], IconName> = {
    created: 'plus',
    assigned: 'me',
    edited: 'edit',
    split: 'group',
    paused: 'clock',
    resumed: 'right',
    labels: 'tag',
    estimate: 'tag',
    comment: 'comment',
    link: 'link',
    jira: 'issue',
    stage: 'board',
    pr: 'pr',
    review: 'review',
    ci: 'ci',
    release: 'rocket',
  };
  /** Lines a laptop reported: they name whose laptop said so after the words, in muted text, never as the one who
   *  did it (a PR merged on GitHub, seen by that laptop). */
  const FACT = new Set<HistoryEntry['kind']>(['stage', 'pr', 'review', 'ci', 'release']);
  /** Dates as "Dec 9", the first letter as the server wrote it (it follows a name). */
  const keepCase = (t: string) => {
    const p = prose(t);
    return t[0] === t[0]?.toLowerCase() ? p[0].toLowerCase() + p.slice(1) : p;
  };
  let all = $state(false);
  const now = Date.now();
  /** The viewer's own calendar day (YYYY-MM-DD), the same day the times below are in. */
  const dayKey = (t: string | number) => new Date(t).toLocaleDateString('en-CA');
  const today = dayKey(now);
  const yesterday = dayKey(now - 86_400_000);
  const label = (k: string) => (k === today ? 'Today' : k === yesterday ? 'Yesterday' : day(k, now));
  const time = (t: string) => new Date(t).toLocaleTimeString('en', { hour: '2-digit', minute: '2-digit', hour12: false });
  const shown = $derived(all ? history : history.slice(0, FIRST));
  const days = $derived.by(() => {
    const out: { key: string; items: HistoryEntry[] }[] = [];
    for (const h of shown) {
      const k = dayKey(h.at);
      if (out.at(-1)?.key !== k) out.push({ key: k, items: [] });
      out.at(-1)!.items.push(h);
    }
    return out;
  });
  /** A failed CI or a change asked for reads as a warning. */
  const tone = (h: HistoryEntry) => (h.kind === 'ci' && h.text.includes('failed') ? 'bad' : h.kind === 'ci' || h.kind === 'release' ? 'good' : '');
</script>

<section class="history" aria-labelledby="hi-{card.id}">
  <h3 class="section-title" id="hi-{card.id}">History</h3>
  {#each days as d (d.key)}
    <div class="day">
      <h4>{label(d.key)}</h4>
      <ol>
        {#each d.items as h, i (i)}
          <li data-kind={h.kind}>
            <span class="ic {tone(h)}"><Icon name={ICON[h.kind] ?? 'more'} size={12} /></span>
            <span class="what">
              {#if h.by && !FACT.has(h.kind)}<b>{hub.name(h.by)}</b> {keepCase(h.text)}{:else}{prose(h.text)}{/if}
              {#if h.link && safeUrl(h.link)}<a href={safeUrl(h.link)} target="_blank" rel="noreferrer" aria-label="Open the pull request on GitHub"><Icon name="external" size={11} /></a>{/if}
              {#if h.by && FACT.has(h.kind)}<span class="via">· {hub.name(h.by)}'s laptop</span>{/if}
            </span>
            <time datetime={h.at}>{time(h.at)}</time>
          </li>
        {/each}
      </ol>
    </div>
  {/each}
  {#if history.length > FIRST}
    <button class="more" onclick={() => (all = !all)}>{all ? 'Show less' : `Show all ${history.length}`}</button>
  {/if}
</section>

<style>
  .history {
    display: grid;
    gap: var(--s2);
  }
  .day {
    display: grid;
    gap: 2px;
  }
  h4 {
    margin: var(--s2) 0 2px;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  ol {
    margin: 0;
    padding: 0 0 0 9px;
    list-style: none;
    border-left: 1px solid var(--line);
  }
  li {
    position: relative;
    display: grid;
    grid-template-columns: 18px minmax(0, 1fr) auto;
    align-items: baseline;
    gap: var(--s2);
    padding: 3px 0 3px 4px;
    font-size: var(--text-sm);
  }
  .ic {
    display: inline-grid;
    place-items: center;
    width: 18px;
    height: 18px;
    margin-left: -19px;
    border-radius: 50%;
    background: var(--surface-app);
    color: var(--text-3);
    align-self: center;
  }
  .ic.bad {
    color: var(--red-ink);
  }
  .ic.good {
    color: var(--green-ink);
  }
  .what {
    color: var(--text-2);
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .what b {
    color: var(--text);
    font-weight: 600;
  }
  .via {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .what a {
    display: inline-flex;
    vertical-align: -1px;
    color: var(--text-3);
  }
  .what a:hover {
    color: var(--accent-ink);
  }
  time {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-variant-numeric: tabular-nums;
  }
  .more {
    all: unset;
    justify-self: start;
    color: var(--accent-ink);
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .more:hover {
    text-decoration: underline;
  }
  .more:focus-visible {
    outline: 2px solid var(--accent);
  }
</style>
