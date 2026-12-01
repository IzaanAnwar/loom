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
    jira: 'ticket',
    stage: 'board',
    pr: 'pr',
    review: 'review',
    ci: 'ci',
    release: 'rocket',
  };
  /** Lines a laptop reported: whose laptop said so is the subject, never the one who did it (a PR merged on
   *  GitHub, seen by that laptop). */
  const FACT = new Set<HistoryEntry['kind']>(['stage', 'pr', 'review', 'ci', 'release']);
  /** CI results and reviews fold into one line per run of them. */
  const NOISY = new Set<HistoryEntry['kind']>(['ci', 'review']);
  /** Every line reads the same: who (bold), then what they did. */
  const who = (h: HistoryEntry): string =>
    h.by === null ? (h.kind === 'jira' ? 'Jira sync' : 'The hub') : FACT.has(h.kind) ? `${hub.name(h.by)}'s laptop` : hub.name(h.by);
  /** The words after the name: people by their names, a module by its title, dates as "Dec 9". */
  const words = (h: HistoryEntry): string => {
    const t = prose(h.text)
      .replace(/\b(assigned (?:it )?to) ([^\s,;]+)/i, (_, v: string, id: string) => `${v} ${hub.name(id.replace(/\.$/, ''))}`)
      .replace(/ \(module ([A-Za-z0-9]+-\d+)\)/g, (_, id: string) => ` in ${hub.card(id)?.title ?? id}`);
    // "Set the size" follows a name in lower case; "CI", "PR" and keys keep theirs.
    return /^[A-Z][a-z]/.test(t) ? t[0].toLowerCase() + t.slice(1) : t;
  };
  let all = $state(false);
  let unfolded = $state<Set<string>>(new Set());
  const now = Date.now();
  /** The viewer's own calendar day (YYYY-MM-DD), the same day the times below are in. */
  const dayKey = (t: string | number) => new Date(t).toLocaleDateString('en-CA');
  const today = dayKey(now);
  const yesterday = dayKey(now - 86_400_000);
  const label = (k: string) => (k === today ? 'Today' : k === yesterday ? 'Yesterday' : day(k, now));
  const time = (t: string) => new Date(t).toLocaleTimeString('en', { hour: '2-digit', minute: '2-digit', hour12: false });
  const shown = $derived(all ? history : history.slice(0, FIRST));
  type Row = { key: string; items: HistoryEntry[] };
  const days = $derived.by(() => {
    const out: { key: string; rows: Row[] }[] = [];
    for (const h of shown) {
      const k = dayKey(h.at);
      if (out.at(-1)?.key !== k) out.push({ key: k, rows: [] });
      const rows = out.at(-1)!.rows;
      const last = rows.at(-1);
      if (last && NOISY.has(h.kind) && NOISY.has(last.items[0].kind)) last.items.push(h);
      else rows.push({ key: `${k}:${h.at}:${rows.length}`, items: [h] });
    }
    return out;
  });
  const fold = (r: Row) => {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- a fresh copy, assigned whole to the state
    const n = new Set(unfolded);
    if (n.has(r.key)) n.delete(r.key);
    else n.add(r.key);
    unfolded = n;
  };
  /** A failed CI reads as a warning, a pass or a release as good. */
  const tone = (h: HistoryEntry) => (h.kind === 'ci' && h.text.includes('failed') ? 'bad' : h.kind === 'ci' || h.kind === 'release' ? 'good' : '');
  const foldText = (items: HistoryEntry[]) => {
    const ci = items.filter((h) => h.kind === 'ci').length;
    const rv = items.length - ci;
    const what = ci && rv ? 'CI and review events' : ci ? 'CI results' : 'reviews';
    return `${items.length} ${what}`;
  };
</script>

<section class="history" aria-labelledby="hi-{card.id}">
  <h3 class="section-title" id="hi-{card.id}">History</h3>
  {#each days as d (d.key)}
    <div class="day">
      <h4>{label(d.key)}</h4>
      <ol>
        {#each d.rows as r (r.key)}
          {#if r.items.length > 1 && !unfolded.has(r.key)}
            {@const bad = r.items.some((h) => tone(h) === 'bad')}
            <li class="folded">
              <span class="ic {bad ? 'bad' : 'good'}"><Icon name="ci" size={12} /></span>
              <button class="what fold" onclick={() => fold(r)} aria-expanded="false">
                <b>{who(r.items[0])}</b> reported {foldText(r.items)}{bad ? ', one failing' : ''}
                <Icon name="down" size={11} />
              </button>
              <time datetime={r.items[0].at}>{time(r.items.at(-1)!.at)}–{time(r.items[0].at)}</time>
            </li>
          {:else}
            {#if r.items.length > 1}
              <li class="folded"><span class="ic"></span><button class="what fold" onclick={() => fold(r)} aria-expanded="true">Hide {foldText(r.items)}<Icon name="down" size={11} /></button><span></span></li>
            {/if}
            {#each r.items as h, i (i)}
              <li data-kind={h.kind}>
                <span class="ic {tone(h)}"><Icon name={ICON[h.kind] ?? 'more'} size={12} /></span>
                <span class="what">
                  <b>{who(h)}</b> {words(h)}
                  {#if h.link && safeUrl(h.link)}<a href={safeUrl(h.link)} target="_blank" rel="noreferrer" aria-label="Open the pull request on GitHub"><Icon name="external" size={11} /></a>{/if}
                </span>
                <time datetime={h.at}>{time(h.at)}</time>
              </li>
            {/each}
          {/if}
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
  /* No rail: the icons stand in a column of their own, 10px from the words. */
  ol {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: 16px minmax(0, 1fr) auto;
    align-items: baseline;
    column-gap: 10px;
    padding: 3px 0;
    font-size: var(--text-sm);
  }
  .ic {
    display: inline-grid;
    place-items: center;
    width: 16px;
    height: 16px;
    color: var(--text-3);
    align-self: center;
  }
  .ic.bad {
    color: var(--red-ink);
  }
  .ic.good {
    color: var(--green-ink);
  }
  .fold {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    min-height: 24px;
    cursor: pointer;
  }
  .fold:hover {
    color: var(--text);
  }
  .fold:focus-visible {
    outline: 2px solid var(--accent);
  }
  .folded .fold[aria-expanded='true'] :global(svg) {
    transform: rotate(180deg);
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
