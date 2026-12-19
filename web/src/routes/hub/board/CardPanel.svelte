<script lang="ts">
  import { untrack } from 'svelte';
  import { SIZES, type Card, type CardPr, type Priority, type Size } from '../../../lib/hub-types';
  import type { CiState } from '../../../lib/types';
  import { STAGE_LABEL } from '../../../lib/stages';
  import { ago, safeUrl } from '../../../lib/format';
  import Icon from '../../../lib/icons/Icon.svelte';
  import Avatar from '../../../lib/icons/Avatar.svelte';
  import PriorityIcon from '../../../lib/icons/PriorityIcon.svelte';
  import PrChip from '../../../lib/icons/PrChip.svelte';
  import SidePanel from '../../../shell/SidePanel.svelte';
  import { COLUMN_LABEL, cap, count, day, hub, hubApi, prose } from '../hub.svelte';
  import ColumnIcon from './ColumnIcon.svelte';
  import NewFeature from './NewFeature.svelte';
  import CardDescription from './CardDescription.svelte';
  import CardLabels from './CardLabels.svelte';
  import CardJira from './CardJira.svelte';
  import CardLinks from './CardLinks.svelte';
  import CardComments from './CardComments.svelte';
  import CardHistory from './CardHistory.svelte';
  import CardTarget from './CardTarget.svelte';
  import { pathOf } from '../route';

  /** One commitment in full: its parts by stage, the finish range, what holds it, its PRs and what happened. */
  let { card }: { card: Card } = $props();

  let splitting = $state(false);
  let assigning = $state(false);
  /** Closing or cancelling it: the reason box is open. */
  let ending = $state<'close' | 'cancel' | null>(null);
  let reason = $state('');
  let saving = $state(false);
  const ENDED = { closed: 'Closed without shipping', cancelled: 'Cancelled' } as const;
  let error = $state<string | null>(null);
  const now = Date.now();

  /** The parts in four buckets; done counts as the board's card does (QA verified or in prod). */
  const buckets = $derived.by(() => {
    const r = card.rollup;
    return [
      { key: 'idle', label: 'Not started', n: r.planned, title: 'Planned' },
      { key: 'building', label: 'Building', n: r.building + r.in_pr + r.merged, title: 'Building, in PR or merged' },
      { key: 'qa', label: 'On QA', n: r.on_qa, title: 'On QA' },
      { key: 'done', label: 'Done', n: r.qa_verified + r.in_prod, title: 'QA verified or in prod' },
    ];
  });
  const doneOf = (c: Card) => c.rollup.qa_verified + c.rollup.in_prod;
  const PRIORITY_WORD: Record<Priority, string> = { urgent: 'Urgent', high: 'High', medium: 'Medium', low: 'Low', none: 'No priority' };
  /** "for 3 days", "for 5 hours": how long a card has been in its column. */
  function lasting(since: string): string {
    const mins = Math.max(0, (now - Date.parse(since)) / 60_000);
    if (mins < 60) return `for ${count(Math.max(1, Math.round(mins)), 'minute')}`;
    if (mins < 24 * 60) return `for ${count(Math.round(mins / 60), 'hour')}`;
    return `for ${count(Math.round(mins / (24 * 60)), 'day')}`;
  }
  /** Whether the finish range meets the target date. */
  const track = $derived.by(() => {
    const f = card.forecast;
    const t = card.target_date;
    if (!f || !t) return null;
    if (f.p85 <= t) return { text: `on track for ${day(t)}`, tone: '' };
    if (f.p50 <= t) return { text: `may miss ${day(t)}`, tone: 'warn' };
    return { text: `late for ${day(t)}`, tone: 'bad' };
  });
  const CI: Record<string, CiState> = { passing: 'success', failing: 'failure', pending: 'pending' };
  const prCi = (pr: CardPr): CiState => (pr.ci ? CI[pr.ci] : 'none');
  const modules = $derived(card.modules.map((id) => hub.card(id)).filter((c) => !!c));
  const parent = $derived(hub.card(card.parent));
  const reworked = $derived(Object.values(card.rework).some((n) => n > 0));

  async function size(e: Event) {
    const v = (e.currentTarget as HTMLSelectElement).value as Size | '';
    error = await hub.write(() => hubApi.edit(card.id, { estimate: v || null }));
  }

  async function priority(e: Event) {
    const v = (e.currentTarget as HTMLSelectElement).value as Priority;
    error = await hub.write(() => hubApi.edit(card.id, { priority: v }));
  }

  /** An owner shows on the overview, the people page and a module's feature: the board is read again. */
  async function assign(e: Event) {
    const v = (e.currentTarget as HTMLSelectElement).value;
    assigning = true;
    error = await hub.write(() => hubApi.assign(card.id, { assignee: v || null }), { board: true });
    assigning = false;
  }

  /** A cancelled card leaves the columns, so the board is read again; modules end with their feature. */
  async function end() {
    const why = reason.trim();
    if (!ending || !why) return;
    saving = true;
    error = await hub.write(() => hubApi.edit(card.id, ending === 'cancel' ? { cancel: why } : { close: why }), { board: true });
    saving = false;
    if (!error) {
      ending = null;
      reason = '';
    }
  }

  /** The card's whole history and comments, read when the panel opens on it. */
  const story = $derived(hub.story?.card.id === card.id ? hub.story : null);
  $effect(() => {
    const id = card.id;
    if (untrack(() => hub.story?.card.id) !== id) {
      hub.story = null;
      void hub.loadStory(id);
    }
  });

  function onkey(e: KeyboardEvent) {
    if (e.key === 'Escape' && ending && !e.defaultPrevented) {
      e.preventDefault();
      ending = null;
      return;
    }
    if (e.key === 'Escape' && !splitting && !e.defaultPrevented) hub.close();
  }

  let copied = $state(false);
  async function copyLink() {
    const url = hub.link(card.id);
    try {
      await navigator.clipboard.writeText(url);
      copied = true;
      setTimeout(() => (copied = false), 1600);
    } catch {
      hub.notify(`Couldn't copy the link: ${url}`);
    }
  }
  const focused = (p: { person: string; work_id: string }) => hub.focus?.person === p.person && hub.focus.id === p.work_id;
  const reveal = (el: HTMLElement) => el.scrollIntoView({ block: 'center' });
</script>

<svelte:window onkeydown={onkey} />

<SidePanel label="{card.id} details" onclose={() => hub.close()} data-hub-panel={card.id}>
  {#snippet actions()}
    <span class="pid">{card.id}</span>
    <button class="btn ghost small copy" onclick={copyLink} aria-label={copied ? 'Link copied' : 'Copy link'} title={hub.link(card.id)}>
      <Icon name={copied ? 'check' : 'link'} size={13} />{copied ? 'Copied' : 'Copy link'}
    </button>
    <span class="sr-only" aria-live="polite">{copied ? 'Link copied' : ''}</span>
    {#if !card.parent && !card.ended}<button class="btn ghost small" onclick={() => (splitting = true)}><Icon name="group" size={13} />Split into modules</button>{/if}
    {#if !card.ended}
      <button class="btn ghost small" onclick={() => (ending = 'close')} aria-pressed={ending === 'close'}>Close</button>
      <button class="btn ghost small" onclick={() => (ending = 'cancel')} aria-pressed={ending === 'cancel'}>Cancel card</button>
    {/if}
  {/snippet}
  {#snippet hint()}<kbd>Esc</kbd> close{/snippet}

  <article class="detail">
    {#if parent}<button class="up" onclick={() => hub.open(parent.id)}>Module of {parent.id} {parent.title}</button>{/if}
    <h2>{card.title}</h2>
    <CardDescription {card} />

    <dl class="props">
      <dt>Stage</dt>
      <dd><ColumnIcon column={card.column} />{COLUMN_LABEL[card.column]} <span class="faint">{lasting(card.column_since)}</span></dd>
      <dt>Owner</dt>
      <dd>
        <select class="input slim" value={card.assignee ?? ''} onchange={assign} disabled={assigning} aria-label="Owner">
          <option value="">Unassigned</option>
          {#each hub.board?.people ?? [] as p (p.id)}<option value={p.id}>{p.name ?? p.id}</option>{/each}
        </select>
      </dd>
      <dt>Priority</dt>
      <dd>
        <PriorityIcon priority={card.priority} />
        <select class="input slim short" value={card.priority} onchange={priority} aria-label="Priority">
          {#each Object.entries(PRIORITY_WORD) as [k, w] (k)}<option value={k}>{w}</option>{/each}
        </select>
      </dd>
      <dt>Target</dt>
      <dd><CardTarget {card} onerror={(e) => (error = e)} /></dd>
      <dt>Size</dt>
      <dd>
        <select class="input slim" value={card.estimate ?? ''} onchange={size} aria-label="Size">
          <option value="">No size</option>
          {#each SIZES as z (z)}<option value={z}>{z.toUpperCase()}</option>{/each}
        </select>
      </dd>
      <dt>Labels</dt>
      <dd><CardLabels {card} /></dd>
      {#if card.repo}<dt>Repo</dt><dd class="mono">{card.repo}</dd>{/if}
      <dt>Jira</dt>
      <dd class="wrap"><CardJira {card} /></dd>
    </dl>
    {#if error}<p class="error" role="alert">{error}</p>{/if}

    {#if card.ended}
      <section class="ended" aria-label={ENDED[card.ended]}>
        <p><b>{ENDED[card.ended]}</b>{#if card.end_reason}: {card.end_reason}{/if}</p>
      </section>
    {:else if ending}
      <form
        class="end"
        onsubmit={(e) => {
          e.preventDefault();
          void end();
        }}
      >
        <label class="field" for="end-reason">
          {ending === 'cancel'
            ? 'Why cancel it? It leaves the board, and its owner’s laptop item is cancelled.'
            : 'Why close it without shipping? It moves to Shipped as done.'}
        </label>
        <!-- svelte-ignore a11y_autofocus -->
        <textarea id="end-reason" rows="2" bind:value={reason} placeholder="A duplicate of another card" autofocus></textarea>
        <div class="end-actions">
          <button class="btn small {ending === 'cancel' ? 'danger' : 'primary'}" type="submit" disabled={!reason.trim() || saving}>
            {ending === 'cancel' ? 'Cancel card' : 'Close card'}
          </button>
          <button class="btn ghost small" type="button" onclick={() => (ending = null)}>Keep it open</button>
        </div>
      </form>
    {/if}

    {#if card.blocked_by.length}
      <section class="blocked" aria-label="Blocked">
        <Icon name="block" size={14} />
        <p>Blocked by {#each card.blocked_by as b, i (b)}{i ? ', ' : ''}<button class="inline" onclick={() => hub.open(b)}>{b}</button>{/each}: it waits until {card.blocked_by.length === 1 ? 'that card ships' : 'those cards ship'}.</p>
      </section>
    {/if}

    {#if card.at_risk}
      <section class="risk" aria-label="At risk">
        <Icon name="flag" size={14} />
        <div>{#each card.risk_reasons as r (r)}<p>{prose(r)}</p>{/each}</div>
      </section>
    {/if}

    <section>
      <h3 class="section-title">Parts <span class="count">{doneOf(card)} of {card.rollup.total} done</span></h3>
      {#if card.rollup.total}
        <div class="bar" role="img" aria-label={buckets.map((b) => `${b.label} ${b.n}`).join(', ')}>
          {#each buckets as b (b.key)}{#if b.n}<span class="seg {b.key}" style:flex={b.n} title="{b.title}: {b.n}"></span>{/if}{/each}
        </div>
        <ul class="legend">
          {#each buckets.filter((b) => b.n) as b (b.key)}<li title={b.title}><span class="sw {b.key}"></span>{b.label}<b>{b.n}</b></li>{/each}
        </ul>
      {:else}
        <p class="faint">No laptop item under it yet. It shows here once its owner's agents start on it.</p>
      {/if}
    </section>

    <section>
      <h3 class="section-title">Likely done</h3>
      {#if card.forecast}
        <p class="forecast" class:thin={card.forecast.thin}>
          <b title="Half the time by the first date, 85% of the time by the second (P50–P85); {card.forecast.basis}">{day(card.forecast.p50)} – {day(card.forecast.p85)}</b>
          {#if track}<span class="track {track.tone}">· {track.text}</span>{/if}
        </p>
        <p class="faint small">Based on {count(card.forecast.sample_size, 'finished item')}.</p>
        {#if card.forecast.thin}<p class="faint small">Few finished items to go on, so treat this range as rough.</p>{/if}
      {:else}
        <p class="faint">No forecast yet: its owner's laptop has not planned it.{#if card.estimate} Size {card.estimate.toUpperCase()}.{/if}</p>
      {/if}
    </section>

    {#if card.waiting.length || (card.paused && !card.paused.met_at)}
      <section>
        <h3 class="section-title">Waiting on</h3>
        <ul class="rows">
          {#if card.paused && !card.paused.met_at}
            <li><span class="chip warning">Paused</span><span>Until {card.paused.text}</span><span class="faint">{ago(card.paused.since, now)} · by {hub.name(card.paused.by)}</span></li>
          {/if}
          {#each card.waiting as w (w.since + w.what)}
            <li>
              <span class="chip {w.kind === 'owner' ? 'waiting' : ''}">{w.kind === 'external' ? cap(w.who) : w.kind === 'owner' ? `${hub.name(w.who)}'s decision` : hub.name(w.who)}</span>
              <span>{w.what}</span>
              <span class="faint">{ago(w.since, now)}</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if modules.length}
      <section>
        <h3 class="section-title">Modules <span class="count">{modules.length}</span></h3>
        <ul class="rows">
          {#each modules as m (m.id)}
            <li class="mod">
              <ColumnIcon column={m.column} />
              <button class="link" onclick={() => hub.open(m.id)}><span class="key">{m.id}</span> {m.title}</button>
              <span class="faint">{COLUMN_LABEL[m.column]}</span>
              <span class="who">{#if m.assignee}<Avatar who={m.assignee} label={hub.name(m.assignee)} size={16} /><span aria-hidden="true">{hub.name(m.assignee)}</span>{:else}<span class="faint">Unassigned</span>{/if}</span>
              <span class="faint num">{m.rollup.total ? `${doneOf(m)}/${m.rollup.total} parts` : 'No parts yet'}</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    <CardLinks {card} />

    {#if card.prs.length}
      <section>
        <h3 class="section-title">Pull requests <span class="count">{card.prs.length}</span></h3>
        <ul class="rows">
          {#each card.prs as pr (pr.url)}
            <li>
              {#if pr.number !== null}<PrChip url={pr.url} number={pr.number} state={pr.state} ci={prCi(pr)} review="none" />{:else}<a href={safeUrl(pr.url)} target="_blank" rel="noreferrer">{pr.url}</a>{/if}
              {#if pr.repo}<span class="faint mono">{pr.repo}</span>{/if}
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if card.parts.length}
      <section>
        <h3 class="section-title">Laptop items <span class="count">{card.parts.length}</span></h3>
        <ul class="rows">
          {#each card.parts as p (p.person + p.work_id)}
            <li class:focus={focused(p)} aria-current={focused(p) || undefined} {@attach focused(p) && reveal}>
              <Avatar who={p.person} label={hub.name(p.person)} size={16} />
              <a class="mono item" href={pathOf({ page: 'board', target: { kind: 'item', person: p.person, id: p.work_id } })} onclick={(e) => {
                if (e.metaKey || e.ctrlKey || e.shiftKey) return;
                e.preventDefault();
                hub.openItem(p.person, p.work_id);
              }}>{p.label ?? p.work_id}</a><span>{STAGE_LABEL[p.stage]}</span><span class="faint">{ago(p.since, now)}</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if reworked}
      <section>
        <h3 class="section-title">Rework</h3>
        <ul class="nums">
          <li>{count(card.rework.review_rounds, 'review round')}</li>
          <li>{count(card.rework.reopened, 'part')} reopened</li>
          <li>{count(card.rework.rejected_rounds, 'rejected answer')}</li>
          <li>{card.rework.red_after_merge} red after merge</li>
          <li>{count(card.rework.mistakes_escaped, 'mistake')} escaped</li>
        </ul>
      </section>
    {/if}

    {#if card.release_notes}
      <section>
        <h3 class="section-title">Release notes</h3>
        <p class="notes">{card.release_notes}</p>
      </section>
    {/if}

    <CardComments {card} comments={story?.comments ?? null} />

    <CardHistory {card} history={story?.history ?? card.history} />
  </article>
</SidePanel>

{#if splitting}<NewFeature parent={card} onclose={() => (splitting = false)} />{/if}

<style>
  .copy {
    min-width: 92px;
  }
  .rows li.focus {
    margin: 0 calc(-1 * var(--s2));
    padding-inline: var(--s2);
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
  }
  a.item {
    color: inherit;
    text-decoration: none;
  }
  a.item:hover {
    text-decoration: underline;
  }
  .pid {
    color: var(--text-3);
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
    padding: 0 var(--s1);
  }
  .detail {
    display: grid;
    gap: var(--s5);
    padding: var(--s4) var(--s5) var(--s8);
  }
  .up {
    all: unset;
    justify-self: start;
    margin-bottom: calc(-1 * var(--s4));
    color: var(--text-3);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .up:hover {
    color: var(--text);
  }
  .up:focus-visible,
  .link:focus-visible {
    outline: 2px solid var(--accent);
  }
  h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 600;
    line-height: 1.3;
    letter-spacing: -0.01em;
  }
  .blocked {
    display: flex;
    gap: var(--s2);
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    background: var(--red-soft);
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
  .blocked p {
    margin: 0;
  }
  .inline {
    all: unset;
    font-weight: 600;
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
  }
  .inline:focus-visible {
    outline: 2px solid var(--accent);
  }
  dd.wrap {
    flex-wrap: wrap;
  }
  .props {
    display: grid;
    grid-template-columns: 96px 1fr;
    gap: 6px var(--s3);
    margin: 0;
    font-size: var(--text-sm);
  }
  /* Each label sits on its field's line: both 28px tall. */
  dt {
    color: var(--text-3);
    line-height: 28px;
  }
  dd {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    min-height: 28px;
  }
  /* One inline-edit look for every field: a quiet control that shows its border on hover and focus. */
  /* One width for every field, so their chevrons line up in one column; Priority's icon comes out of its width. */
  .slim,
  dd :global(.trigger) {
    width: 168px;
    min-height: 26px;
    padding: 0 22px 0 6px;
    border-color: transparent;
    background-color: transparent;
    font-size: var(--text-sm);
  }
  .slim.short {
    width: calc(168px - 20px);
  }
  .slim:hover,
  .slim:focus-visible,
  dd :global(.trigger:hover),
  dd :global(.trigger:focus-visible) {
    border-color: var(--line-strong);
    background-color: var(--surface);
  }
  .mod .link {
    flex: 1 1 200px;
  }
  .key {
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .who {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
  .risk {
    display: flex;
    gap: var(--s2);
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    background: var(--red-soft);
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
  .risk p {
    margin: 0;
  }
  section {
    display: grid;
    gap: var(--s2);
  }
  .bar {
    display: flex;
    gap: 2px;
    height: 10px;
    border-radius: var(--radius-sm);
    overflow: hidden;
  }
  .bar .seg {
    min-width: 6px;
  }
  .seg,
  .sw {
    background: var(--bar-idle);
  }
  .building {
    background: var(--status-building);
  }
  /* The same colours as the status icons: On QA green, Verified (done) teal. */
  .qa {
    background: var(--green);
  }
  .done {
    background: var(--teal);
  }
  .legend {
    display: flex;
    flex-wrap: wrap;
    gap: 4px var(--s3);
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .legend li {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }
  .legend b {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .sw {
    width: 8px;
    height: 8px;
    border-radius: 2px;
  }
  .forecast {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s2);
    margin: 0;
  }
  .forecast b {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .forecast.thin b {
    color: var(--text-3);
  }
  .track {
    color: var(--text-2);
  }
  .track.warn {
    color: var(--amber-ink);
  }
  .track.bad {
    color: var(--red-ink);
  }
  .small {
    margin: 0;
    font-size: var(--text-xs);
  }
  .rows {
    margin: 0;
    padding: 0;
    list-style: none;
    border-top: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  /* One row height for module, PR, item and linked-card rows: 40px. */
  .rows li {
    box-sizing: border-box;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px var(--s2);
    min-height: 40px;
    padding: 4px 0;
    border-bottom: 1px solid var(--line);
  }
  .link {
    all: unset;
    flex: 1;
    min-width: 0;
    cursor: pointer;
  }
  .link:hover {
    text-decoration: underline;
  }
  .nums {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .nums li {
    font-variant-numeric: tabular-nums;
  }
  .notes {
    margin: 0;
    white-space: pre-wrap;
    font-size: var(--text-sm);
  }
  .ended {
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    border: 1px solid var(--line);
    background: var(--surface);
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .ended p {
    margin: 0;
  }
  .end {
    display: grid;
    gap: var(--s2);
    font-size: var(--text-sm);
  }
  .end textarea {
    width: 100%;
    box-sizing: border-box;
    font: inherit;
  }
  .end-actions {
    display: flex;
    gap: var(--s2);
  }
  .error {
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
</style>
