<script lang="ts">
  import type { Now, NowCard as Card } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText } from '../../lib/format';
  import { decisionPath, link, navigate, workPath } from '../../lib/router.svelte';
  import PageHeader from '../../shell/PageHeader.svelte';
  import PrLine from '../home/PrLine.svelte';
  import NowCard from './NowCard.svelte';
  import Reach from '../shared/Reach.svelte';
  import IdRef from '../../lib/IdRef.svelte';

  /** CER-579: what waits on the owner as a compact queue: one row per ask (its first line, who asks, what it blocks,
   *  how old), grouped into gates, questions and tasks, answered from the row in one pass; the selected ask in full
   *  on the right. Keys: j/k move, 1–9 answer with that option, Enter types an answer, o opens the item. */
  let now = $state<Now | null>(null);
  let failed = $state(false);
  let selectedId = $state<string | null>(null);
  let busy = $state<string | null>(null);
  /** When the selection last changed: a number key right after it would answer an ask the owner has not read. */
  let selectedAt = 0;
  const READ_FIRST_MS = 700;
  $effect(() => {
    void selected?.id;
    selectedAt = Date.now();
  });

  async function load() {
    try {
      now = await api.now();
      failed = false;
    } catch {
      failed = true;
    }
  }
  async function away(on: boolean) {
    now = await api.presence(on ? '12h' : null);
  }
  $effect(() => {
    void live.home?.seq;
    void load();
  });

  type Group = { key: 'gates' | 'questions' | 'tasks'; label: string; one: string; cards: Card[] };
  const groups = $derived.by<Group[]>(() => {
    const cards = now?.cards ?? [];
    const gate = (c: Card) => c.gate_for != null || c.kind === 'approval' || c.kind === 'review';
    const task = (c: Card) => c.kind === 'task' || c.kind === 'command';
    return [
      { key: 'gates' as const, label: 'Gates and approvals', one: 'gate or approval', cards: cards.filter(gate) },
      { key: 'questions' as const, label: 'Questions', one: 'question', cards: cards.filter((c) => !gate(c) && !task(c)) },
      { key: 'tasks' as const, label: 'Tasks for you', one: 'task', cards: cards.filter((c) => !gate(c) && task(c)) },
    ].filter((g) => g.cards.length > 0);
  });
  const order = $derived(groups.flatMap((g) => g.cards));
  const selected = $derived(order.find((c) => c.id === selectedId) ?? order[0] ?? null);
  const oldest = $derived(order.reduce<string | null>((o, c) => (!o || c.opened_at < o ? c.opened_at : o), null));

  /** The first line of prose in an ask, clipped (a table row or a heading says nothing on its own): the row shows
   *  it, the panel the whole text. */
  function first(text: string): string {
    const lines = text.split('\n').map((l) => l.trim()).filter(Boolean);
    let line = (lines.find((l) => !/^[|#>`]/.test(l)) ?? lines[0] ?? text).replace(/[`*_]/g, '');
    if (line.length > 60 && line.indexOf('(') > 20) line = line.slice(0, line.indexOf('(')).trim();
    return line.length > 140 ? `${line.slice(0, 139)}…` : line;
  }

  async function answer(c: Card, option: string) {
    if (busy) return;
    busy = c.id;
    const i = order.findIndex((x) => x.id === c.id);
    const ok = await live.resolveDecision(c.id, () => api.answer(c.id, option), c.work_id);
    busy = null;
    if (ok) {
      // The next ask takes the answered one's place, so a run of answers needs no pointer.
      selectedId = order[i + 1]?.id ?? order[i - 1]?.id ?? null;
      await load();
    }
  }

  /** A task with no options is cleared with Done. */
  function answers(c: Card): string[] {
    return c.options.length ? c.options : c.kind === 'task' || c.kind === 'command' ? ['Done'] : [];
  }

  function move(by: number) {
    if (!order.length) return;
    const i = Math.max(0, order.findIndex((c) => c.id === selected?.id));
    const next = order[Math.min(order.length - 1, Math.max(0, i + by))];
    selectedId = next.id;
    document.querySelector(`[data-row="${next.id}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  function pick(id: string) {
    selectedId = id;
    // Narrow screens show the ask in full under the queue: bring it into view.
    if (window.matchMedia('(max-width: 900px)').matches) {
      requestAnimationFrame(() => document.querySelector('.detail')?.scrollIntoView({ block: 'start', behavior: 'smooth' }));
    }
  }

  function keydown(e: KeyboardEvent) {
    const t = e.target as HTMLElement | null;
    if (t && (t.closest('input, textarea, select, [contenteditable="true"]') || e.metaKey || e.ctrlKey || e.altKey)) return;
    if (e.key === 'j' || e.key === 'ArrowDown') move(1);
    else if (e.key === 'k' || e.key === 'ArrowUp') move(-1);
    else if (/^[1-9]$/.test(e.key) && selected) {
      if (Date.now() - selectedAt < READ_FIRST_MS) return;
      const o = answers(selected)[Number(e.key) - 1];
      if (!o) return;
      void answer(selected, o);
    } else if (e.key === 'Enter' && selected) {
      document.querySelector<HTMLInputElement>(`[data-now="${selected.id}"] [data-other]`)?.focus();
    } else if (e.key === 'o' && selected?.work_id) navigate(workPath(selected.work_id));
    else return;
    e.preventDefault();
  }
</script>

<svelte:window onkeydown={keydown} />

<main data-page="now">
  <PageHeader title="Needs you" icon="inbox">
    {#if now}
      <button class="btn small" class:on={now.away} aria-pressed={now.away} onclick={() => away(!now!.away)}>
        {now.away ? 'Away: questions come here first' : "I'm away"}
      </button>
    {/if}
  </PageHeader>
  <div class="page">
    {#if !now && !failed}
      <div class="skeleton" aria-busy="true"></div>
    {:else if failed && !now}
      <p class="muted">Couldn't load what waits on you. <button class="btn small" onclick={load}>Retry</button></p>
    {:else if now}
      {#if now.sync_stalled}
        <p class="stale" role="status" data-sync="stalled">{now.sync_stalled}</p>
      {/if}
      <div class="strip" data-summary>
        {#if now.needs.count === 0}
          <span>Nothing waits on you. Questions from any session land here first.</span>
        {:else}
          <span><b>{now.needs.count}</b> waiting</span>
          {#if oldest}<span>oldest asked <b>{agoText(oldest, clock.now)}</b></span>{/if}
          {#each groups as g (g.key)}<span><b>{g.cards.length}</b> {g.cards.length === 1 ? g.one : g.label.toLowerCase()}</span>{/each}
          {#if now.needs.messages?.length}<span><b>{now.needs.messages.length}</b> messages</span>{/if}
          {#if now.needs.reviews.length}<span><b>{now.needs.reviews.length}</b> reviews</span>{/if}
          <span class="keys" aria-hidden="true"><kbd>j</kbd> <kbd>k</kbd> move · <kbd>1</kbd>…<kbd>9</kbd> answer · <kbd>↵</kbd> own words · <kbd>o</kbd> item</span>
        {/if}
      </div>
      <Reach reach={now.reach} folded />
      <div class="split" class:single={!selected}>
        <div class="queue">
          {#each groups as g (g.key)}
            <section aria-labelledby="g-{g.key}">
              <h2 id="g-{g.key}">{g.label} <span class="n">{g.cards.length}</span></h2>
              <ul class="rows" aria-label={g.label}>
                {#each g.cards as c (c.id)}
                  <li
                    class="row"
                    class:sel={selected?.id === c.id}
                    aria-current={selected?.id === c.id ? 'true' : undefined}
                    data-row={c.id}
                    onclick={() => pick(c.id)}
                    onkeydown={() => {}}
                    role="presentation"
                  >
                    <span class="ask" title={c.ask}>{first(c.what || c.ask)}</span>
                    <span class="meta">
                      <span>{c.session_name ?? c.asked_by}</span>
                      {#if c.gate_for}<span class="gate">{c.gate_for} gate</span>{/if}
                      {#if c.work}<span class="on-item">on <IdRef id={c.work.id} /></span>{/if}
                      {#if c.unblocks}<span class="blocks" title={c.unblocks}>blocks {first(c.unblocks)}</span>{/if}
                    </span>
                    <span class="age" title={c.opened_at}>{agoText(c.opened_at, clock.now)}</span>
                    {#if answers(c).length}
                      <span class="chips" role="group" aria-label="Answer {c.id}">
                        {#each answers(c).slice(0, 3) as o, i (o)}
                          <button
                            class="chip"
                            disabled={busy !== null}
                            onclick={(e) => (e.stopPropagation(), void answer(c, o))}
                            title={c.descriptions[i] || o}
                            aria-label="{o}: answer {c.id}">{o}</button
                          >
                        {/each}
                        {#if c.options.length > 3}<span class="more">+{c.options.length - 3}</span>{/if}
                      </span>
                    {/if}
                  </li>
                {/each}
              </ul>
            </section>
          {/each}
          {#if now.needs.messages?.length}
            <section aria-labelledby="g-msg">
              <h2 id="g-msg">Messages to you <span class="n">{now.needs.messages.length}</span></h2>
              <ul class="list">
                {#each now.needs.messages as m (m.id)}
                  <li>
                    <span class="who">{m.from_name ?? m.from_actor} · {agoText(m.at, clock.now)}</span>
                    <a href="/room/owner?thread={encodeURIComponent(m.id)}" onclick={link}>{first(m.text)}</a>
                  </li>
                {/each}
              </ul>
            </section>
          {/if}
          {#if now.needs.conflicts?.length}
            <section aria-labelledby="g-conf">
              <h2 id="g-conf">Answers that disagree <span class="n">{now.needs.conflicts.length}</span></h2>
              <ul class="list" data-conflicts>
                {#each now.needs.conflicts as c (`${c.decision}-${c.at}`)}
                  <li>
                    <span class="who">{c.decision}{c.other ? ` and ${c.other}` : ''} · {agoText(c.at, clock.now)}</span>
                    <a href={decisionPath(c.decision)} onclick={link}>{c.what}</a>
                    <span class="pair">Answered “{c.standing}” and “{c.other_answer}”: open it to say which stands.</span>
                  </li>
                {/each}
              </ul>
            </section>
          {/if}
          {#if now.needs.reviews.length}
            <section aria-labelledby="g-rev">
              <h2 id="g-rev">Your reviews <span class="n">{now.needs.reviews.length}</span></h2>
              <ul class="list">
                {#each now.needs.reviews as pr (pr.url)}<PrLine {pr} author />{/each}
              </ul>
            </section>
          {/if}
          {#if now.needs.waiting_on_review}
            <p class="muted quiet">{now.needs.waiting_on_review} approval{now.needs.waiting_on_review === 1 ? '' : 's'} still being reviewed by agents; they come here when ready.</p>
          {/if}
        </div>
        {#if selected}
          <aside class="detail" aria-label="{selected.id} in full">
            {#key selected.id}<NowCard card={selected} keys title={first(selected.what || selected.ask)} onanswered={load} />{/key}
          </aside>
        {/if}
      </div>
    {/if}
  </div>
</main>

<style>
  .stale {
    margin: 0;
    padding: 8px 12px;
    border: 1px solid var(--warning-ink);
    border-radius: var(--radius);
    color: var(--text);
    font-size: var(--text-sm);
  }
  .page {
    padding: var(--s3) var(--s5) 48px;
    display: grid;
    gap: var(--s3);
    max-width: 1320px;
  }
  .strip {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s2) var(--s4);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .strip b {
    color: var(--text);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .keys {
    margin-left: auto;
    font-size: var(--text-xs);
  }
  kbd {
    font: 500 var(--text-xs) var(--mono);
    border: 1px solid var(--line);
    border-radius: 3px;
    padding: 0 4px;
    color: var(--text-2);
  }
  .split {
    display: grid;
    grid-template-columns: minmax(0, 1.25fr) minmax(360px, 1fr);
    gap: var(--s5);
    align-items: start;
  }
  .split.single {
    grid-template-columns: minmax(0, 1fr);
  }
  .queue {
    display: grid;
    gap: var(--s4);
    min-width: 0;
  }
  h2 {
    margin: 0 0 var(--s1);
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text);
  }
  .n {
    color: var(--text-2);
    font-weight: 400;
    font-variant-numeric: tabular-nums;
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .row {
    align-items: center;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    grid-template-areas: 'ask age' 'meta chips';
    gap: 2px var(--s3);
    padding: var(--cell-y) var(--cell-x);
    border-bottom: 1px solid var(--line);
    cursor: pointer;
    outline: none;
  }
  .row:last-child {
    border-bottom: 0;
  }
  .row:hover {
    background: var(--surface-hover);
  }
  .row.sel {
    background: var(--accent-soft);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .ask {
    grid-area: ask;
    font-size: var(--text-sm);
    font-weight: 500;
    color: var(--text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .age {
    grid-area: age;
    font-size: var(--text-xs);
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    text-align: right;
  }
  .meta {
    grid-area: meta;
    display: flex;
    gap: var(--s2);
    min-width: 0;
    font-size: var(--text-xs);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
  }
  .meta .blocks {
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .gate {
    color: var(--warning-ink);
  }
  .on-item {
    display: inline-flex;
    align-items: baseline;
    gap: 4px;
  }
  .chips {
    grid-area: chips;
    display: inline-flex;
    gap: 8px;
    justify-content: flex-end;
    visibility: hidden;
  }
  .row.sel .chips,
  .row:hover .chips,
  .row:focus-within .chips {
    visibility: visible;
  }
  .chip {
    max-width: 150px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-height: 24px;
    padding: 2px 10px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-pill);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .chip:hover:not(:disabled) {
    background: var(--surface-hover);
  }
  .chip:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .more {
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .detail {
    position: sticky;
    top: var(--s3);
    max-height: calc(100vh - 120px);
    overflow: auto;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 8px;
  }
  .list li {
    display: grid;
    gap: 2px;
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: var(--text-sm);
  }
  .pair {
    font-size: var(--text-sm);
  }
  .who,
  .quiet {
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .muted {
    color: var(--text-2);
  }
  .on {
    border-color: var(--accent);
  }
  .skeleton {
    height: 140px;
    border-radius: var(--radius);
    background: var(--control-bg);
  }
  @media (max-width: 900px) {
    .split {
      grid-template-columns: minmax(0, 1fr);
    }
    .detail {
      position: static;
      max-height: none;
    }
    .row {
      grid-template-areas: 'ask age' 'meta meta' 'chips chips';
    }
    .chips {
      justify-content: flex-start;
      margin-top: 4px;
      visibility: visible;
    }
    .keys {
      display: none;
    }
    .page {
      padding: var(--s3) var(--s4) 48px;
    }
  }
</style>
