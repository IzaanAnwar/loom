<script lang="ts" module>
  import type { FeedLine } from '../../lib/types';
  import type { IconName } from '../../lib/icons/Icon.svelte';

  /** Events that can add or change a feed line; any other event leaves the list alone. */
  const FEED_EVENTS = /^(git\.push|commit\.seen|pr\.(opened|merged|closed|ready|reviewed|ci)|deploy\.finished|release\.|install\.recorded|work\.stage_changed|evidence\.added|decision\.(asked|answered|dropped)|msg\.sent|pin\.added|artefact\.added)$/;

  export function feedEvent(type: string): boolean {
    return FEED_EVENTS.test(type);
  }

  export function lineIcon(l: FeedLine): IconName {
    switch (l.kind) {
      case 'push':
        return l.verb === 'tagged' ? 'tag' : 'commit';
      case 'pr':
        return l.verb === 'merged' ? 'merged' : l.verb === 'closed' ? 'x' : l.verb === 'opened' || l.verb === 'ready' ? 'pr' : 'review';
      case 'ci':
        return 'ci';
      case 'deploy':
        return 'rocket';
      case 'release':
        return 'release';
      case 'stage':
        return 'right';
      case 'evidence':
        return 'check';
      case 'decision':
        return 'inbox';
      default:
        return 'comment';
    }
  }

  const byTime = (a: FeedLine, b: FeedLine) => (a.at === b.at ? (a.id < b.id ? 1 : -1) : a.at < b.at ? 1 : -1);

  /** Merges changed and new lines into the list, newest first; lines older than the oldest loaded one wait for paging. */
  export function merge(rows: FeedLine[], fresh: FeedLine[], complete: boolean): FeedLine[] {
    const last = rows.at(-1);
    const byId: Record<string, FeedLine> = Object.fromEntries(rows.map((r) => [r.id, r]));
    for (const f of fresh) {
      if (byId[f.id] || complete || !last || byTime(f, last) <= 0) byId[f.id] = f;
    }
    return Object.values(byId).sort(byTime);
  }
</script>

<script lang="ts">
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { agoText, safeUrl } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { link, workPath } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import { ui } from '../../lib/ui.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import type { Feed } from '../../lib/types';

  /** The feed as one line per fact, newest first: a page at a time, kept live from the stream. */
  let {
    filter = {},
    limit = 50,
    compact = false,
    onload,
  }: { filter?: Record<string, string>; limit?: number; compact?: boolean; onload?: (f: Feed) => void } = $props();

  let rows = $state<FeedLine[]>([]);
  let next = $state<string | null>(null);
  let loading = $state(true);
  let more = $state(false);
  let error = $state<string | null>(null);
  let req = 0;

  const key = $derived(JSON.stringify(filter));
  const newest = () => rows.reduce((m, r) => Math.max(m, r.upd_seq), 0);

  async function load() {
    const mine = ++req;
    loading = true;
    try {
      const page = await api.feed({ ...filter, limit });
      if (mine !== req) return;
      rows = page.rows;
      next = page.next;
      error = null;
      onload?.(page);
    } catch (e) {
      if (mine === req) error = (e as Error).message;
    } finally {
      if (mine === req) loading = false;
    }
  }

  async function loadMore() {
    if (!next || more) return;
    more = true;
    try {
      const page = await api.feed({ ...filter, limit, before: next });
      rows = merge(rows, page.rows, true);
      next = page.next;
    } catch (e) {
      error = (e as Error).message;
    } finally {
      more = false;
    }
  }

  const refresh = throttle(async () => {
    const mine = req;
    try {
      const page = await api.feed({ ...filter, limit, changed_after: newest() });
      if (mine === req) rows = merge(rows, page.rows, next === null);
    } catch {
      // the next event retries
    }
  }, 1000);

  $effect(() => {
    void key;
    void load();
  });
  $effect(() => {
    const e = live.lastEvent;
    if (e && feedEvent(e.type)) refresh();
  });

  const tone = (l: FeedLine) => (l.outcome === 'ok' && (l.kind === 'ci' || l.kind === 'deploy') ? 'ok' : l.outcome === 'fail' ? 'bad' : '');
  const day = (ts: string) => new Date(ts).toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' });
  const groups = $derived.by(() => {
    const out: { day: string; lines: FeedLine[] }[] = [];
    for (const l of rows) {
      const d = day(l.at);
      const last = out.at(-1);
      if (last && last.day === d) last.lines.push(l);
      else out.push({ day: d, lines: [l] });
    }
    return out;
  });
  const inApp = (u: string | null) => !!u && u.startsWith('/');
</script>

{#if error && !rows.length}
  <p class="err" role="alert">Could not read the feed: {error}</p>
{:else if loading && !rows.length}
  <div class="skeleton" aria-busy="true"></div>
{:else if !rows.length}
  <p class="empty">Nothing here yet. Pushes, PRs, CI, deploys and releases land here as they happen.</p>
{:else}
  <p class="sr-only" aria-live="polite" data-latest>{rows[0] ? `Latest: ${rows[0].text}` : ''}</p>
  <div class="feed" class:compact data-feed>
    {#each groups as g (g.day)}
      {#if !compact}<h3 class="day">{g.day}</h3>{/if}
      <ol>
        {#each g.lines as l (l.id)}
          <li class={tone(l)} data-line={l.id}>
            <span class="ic"><Icon name={lineIcon(l)} size={14} /></span>
            <time datetime={l.at} title={new Date(l.at).toLocaleString()}>{agoText(l.at, clock.now)}</time>
            {#if l.url && inApp(l.url)}
              <a class="text" href={l.url} onclick={link}>{l.text}</a>
            {:else if l.url && safeUrl(l.url)}
              <a class="text" href={safeUrl(l.url)} target="_blank" rel="noopener noreferrer">{l.text}</a>
            {:else}
              <span class="text">{l.text}</span>
            {/if}
            <span class="chips">
              {#each l.works.slice(0, compact ? 1 : 3) as w (w.id)}
                <a class="chip" href={workPath(w.id)} onclick={(e) => (e.preventDefault(), ui.openPeek(w.id))} title={w.title}
                  ><StatusIcon state={w.state} />{w.id}</a
                >
              {/each}
              {#if l.works.length > (compact ? 1 : 3)}<span class="chip">+{l.works.length - (compact ? 1 : 3)}</span>{/if}
            </span>
          </li>
        {/each}
      </ol>
    {/each}
    {#if next && !compact}
      <button class="btn ghost small more" onclick={loadMore} disabled={more}>{more ? 'Loading…' : 'Older'}</button>
    {/if}
  </div>
{/if}

<style>
  .feed {
    display: grid;
    gap: var(--s1);
    min-width: 0;
  }
  .day {
    margin: var(--s3) 0 var(--s1);
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-2);
  }
  .day:first-child {
    margin-top: 0;
  }
  ol {
    display: grid;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: 16px 64px minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--s2);
    min-height: 32px;
    padding: 0 var(--s1);
    border-bottom: 1px solid var(--line);
    font-size: var(--text-md);
  }
  .compact li {
    min-height: 28px;
    font-size: var(--text-sm);
  }
  .ic {
    display: inline-flex;
    color: var(--text-2);
  }
  li.ok .ic {
    color: var(--green-ink);
  }
  li.bad .ic {
    color: var(--red-ink);
  }
  time {
    color: var(--text-2);
    font-size: var(--text-sm);
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text);
  }
  a.text:hover {
    color: var(--accent-ink);
    text-decoration: none;
  }
  .chips {
    display: flex;
    gap: var(--s1);
    min-width: 0;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 0 6px;
    height: 20px;
    border: 1px solid var(--line);
    border-radius: var(--radius-pill);
    color: var(--text-2);
    font-family: var(--mono);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  a.chip:hover {
    color: var(--accent-ink);
    border-color: var(--line-strong);
    text-decoration: none;
  }
  .more {
    justify-self: start;
    margin-top: var(--s2);
  }
  .empty {
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .err {
    margin: 0;
    color: var(--red-ink);
  }
  .skeleton {
    height: 160px;
  }
  @media (max-width: 720px) {
    li {
      grid-template-columns: 16px minmax(0, 1fr) auto;
      grid-template-areas: 'ic text text' '. time chips';
      row-gap: 0;
      padding: var(--s1) 0;
      min-height: 44px;
    }
    .ic {
      grid-area: ic;
    }
    .text {
      grid-area: text;
      white-space: normal;
      overflow-wrap: anywhere;
      display: -webkit-box;
      -webkit-line-clamp: 2;
      line-clamp: 2;
      -webkit-box-orient: vertical;
    }
    time {
      grid-area: time;
    }
    .chips {
      grid-area: chips;
      justify-content: flex-end;
    }
  }
</style>
