<script lang="ts">
  import { untrack } from 'svelte';
  import { SIZES, type Card, type CardPr, type Rollup, type Size } from '../../../lib/hub-types';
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

  /** One commitment in full: its parts by stage, the finish range, what holds it, its PRs and what happened. */
  let { card }: { card: Card } = $props();

  let splitting = $state(false);
  let assigning = $state(false);
  let error = $state<string | null>(null);
  const now = Date.now();

  const STAGES: { key: keyof Omit<Rollup, 'total'>; label: string; tone: string }[] = [
    { key: 'planned', label: 'Planned', tone: 's1' },
    { key: 'building', label: 'Building', tone: 's2' },
    { key: 'in_pr', label: 'In PR', tone: 's3' },
    { key: 'merged', label: 'Merged', tone: 's4' },
    { key: 'on_qa', label: 'On QA', tone: 's5' },
    { key: 'qa_verified', label: 'QA verified', tone: 's6' },
    { key: 'in_prod', label: 'In prod', tone: 's7' },
  ];
  const CI: Record<string, CiState> = { passing: 'success', failing: 'failure', pending: 'pending' };
  const prCi = (pr: CardPr): CiState => (pr.ci ? CI[pr.ci] : 'none');
  const modules = $derived(card.modules.map((id) => hub.card(id)).filter((c) => !!c));
  const parent = $derived(hub.card(card.parent));
  const reworked = $derived(Object.values(card.rework).some((n) => n > 0));

  async function size(e: Event) {
    const v = (e.currentTarget as HTMLSelectElement).value as Size | '';
    error = await hub.write(() => hubApi.edit(card.id, { estimate: v || null }));
  }

  async function assign(e: Event) {
    const v = (e.currentTarget as HTMLSelectElement).value;
    assigning = true;
    error = await hub.write(() => hubApi.assign(card.id, { assignee: v || null }));
    assigning = false;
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
    if (e.key === 'Escape' && !splitting && !e.defaultPrevented) hub.peek = null;
  }
</script>

<svelte:window onkeydown={onkey} />

<SidePanel label="{card.id} details" onclose={() => (hub.peek = null)} data-hub-panel={card.id}>
  {#snippet actions()}
    <span class="pid">{card.id}</span>
    {#if !card.parent}<button class="btn ghost small" onclick={() => (splitting = true)}><Icon name="group" size={13} />Split into modules</button>{/if}
  {/snippet}
  {#snippet hint()}<kbd>Esc</kbd> close{/snippet}

  <article class="detail">
    {#if parent}<button class="up" onclick={() => hub.open(parent.id)}>Module of {parent.id} {parent.title}</button>{/if}
    <h2>{card.title}</h2>
    <CardDescription {card} />

    <dl class="props">
      <dt>Stage</dt>
      <dd><ColumnIcon column={card.column} />{COLUMN_LABEL[card.column]} <span class="faint">since {ago(card.column_since, now)}</span></dd>
      <dt>Owner</dt>
      <dd>
        <select class="input slim" value={card.assignee ?? ''} onchange={assign} disabled={assigning} aria-label="Owner">
          <option value="">Unassigned</option>
          {#each hub.board?.people ?? [] as p (p.id)}<option value={p.id}>{p.name ?? p.id}</option>{/each}
        </select>
      </dd>
      <dt>Priority</dt>
      <dd><PriorityIcon priority={card.priority} />{card.priority === 'none' ? 'No priority' : card.priority[0].toUpperCase() + card.priority.slice(1)}</dd>
      <dt>Target</dt>
      <dd>{card.target_date ? day(card.target_date) : '–'}</dd>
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
      <h3 class="section-title">Parts by stage <span class="count">{card.rollup.total}</span></h3>
      {#if card.rollup.total}
        <div class="bar" role="img" aria-label={STAGES.map((s) => `${s.label} ${card.rollup[s.key]}`).join(', ')}>
          {#each STAGES as s (s.key)}{#if card.rollup[s.key]}<span class="seg {s.tone}" style:flex={card.rollup[s.key]} title="{s.label} {card.rollup[s.key]}"></span>{/if}{/each}
        </div>
        <ul class="legend">
          {#each STAGES as s (s.key)}<li class:zero={!card.rollup[s.key]}><span class="sw {s.tone}"></span>{s.label}<b>{card.rollup[s.key]}</b></li>{/each}
        </ul>
      {:else}
        <p class="faint">No laptop item under it yet. It shows here once its owner's agents start on it.</p>
      {/if}
    </section>

    <section>
      <h3 class="section-title">Likely done</h3>
      {#if card.forecast}
        <p class="forecast" class:thin={card.forecast.thin}>
          <b>{day(card.forecast.p50)} – {day(card.forecast.p85)}</b>
          {#if card.estimate}<span class="chip" title="The size people gave it">Size {card.estimate.toUpperCase()}</span>{/if}
          <span class="faint" title="Half the time by the first date, 85% of the time by the second (P50–P85); {card.forecast.basis}"
            >Based on {count(card.forecast.sample_size, 'finished item')}</span
          >
        </p>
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
              <span class="chip {w.kind === 'owner' ? 'warning' : ''}">{w.kind === 'external' ? cap(w.who) : w.kind === 'owner' ? `${hub.name(w.who)}'s decision` : hub.name(w.who)}</span>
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
            <li>
              <ColumnIcon column={m.column} />
              <button class="link" onclick={() => hub.open(m.id)}><span class="mono">{m.id}</span> {m.title}</button>
              {#if m.assignee}<Avatar who={m.assignee} label={hub.name(m.assignee)} size={16} />{:else}<span class="faint">Unassigned</span>{/if}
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
            <li><Avatar who={p.person} label={hub.name(p.person)} size={16} /><span class="mono">{p.work_id}</span><span>{STAGE_LABEL[p.stage]}</span><span class="faint">{ago(p.since, now)}</span></li>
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
    background: var(--amber-soft);
    color: var(--amber-ink);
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
  dt {
    color: var(--text-3);
    line-height: 24px;
  }
  dd {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    min-height: 24px;
  }
  .slim {
    width: auto;
    min-height: 26px;
    padding: 0 22px 0 6px;
    font-size: var(--text-sm);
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
    background: var(--surface-active);
  }
  /* One step per stage, light to dark: planned is pale, in prod is the darkest. */
  .s1 {
    background: color-mix(in oklab, var(--green) 14%, var(--surface));
  }
  .s2 {
    background: color-mix(in oklab, var(--green) 28%, var(--surface));
  }
  .s3 {
    background: color-mix(in oklab, var(--green) 42%, var(--surface));
  }
  .s4 {
    background: color-mix(in oklab, var(--green) 56%, var(--surface));
  }
  .s5 {
    background: color-mix(in oklab, var(--green) 70%, var(--surface));
  }
  .s6 {
    background: color-mix(in oklab, var(--green) 85%, var(--surface));
  }
  .s7 {
    background: var(--green);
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
  .legend li.zero {
    color: var(--text-3);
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
  .rows li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px var(--s2);
    padding: 6px 0;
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
  .error {
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
</style>
