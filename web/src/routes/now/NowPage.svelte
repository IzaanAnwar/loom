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
  import { askGroups } from '../../lib/needs';
  import { throttle } from '../../lib/throttle';
  import { ui } from '../../lib/ui.svelte';

  /** CER-579: what waits on the owner as a compact queue: one row per ask (its first line, who asks, what it blocks,
   *  how old), grouped into gates, questions and tasks, answered from the row in one pass; the selected ask in full
   *  on the right. Keys: j/k move, 1–9 answer with that option, Enter types an answer, o opens the item. */
  let now = $state<Now | null>(null);
  let failed = $state(false);
  /** The ask the owner chose with j/k or a click. Number keys and Enter answer only this one, never an ask that
   *  merely sits first in the list (a new gate sorts above what the owner is reading). */
  let selectedId = $state<string | null>(null);
  let busy = $state<string | null>(null);
  let cardBusy = $state(false);
  /** Keys wait this long after the owner moves the selection, and after any change to the queue the owner did not
   *  make (an ask arriving, or one answered elsewhere), so a key meant for one ask never lands on another. */
  let keysFrom = 0;
  const READ_FIRST_MS = 700;
  const SETTLE_MS = 2000;
  let loadReq = 0;
  /** Asks the owner answered here: their leaving the queue is the owner's own change, whichever read shows it. */
  const mine: Record<string, true> = {};

  async function load() {
    const req = ++loadReq;
    try {
      const n = await api.now();
      if (req !== loadReq) return;
      apply(n);
      failed = false;
    } catch {
      if (req === loadReq) failed = true;
    }
  }
  async function away(on: boolean) {
    const req = ++loadReq;
    const n = await api.presence(on ? '12h' : null);
    if (req === loadReq) apply(n);
  }
  $effect(() => {
    void live.home?.seq;
    void load();
  });
  /** An ask answered, closed or dropped anywhere (a terminal, another tab) leaves the queue at once, without
   *  waiting on the home read (CER-611). */
  const soon = throttle(() => void load(), 500);
  $effect(() => {
    if (live.lastEvent?.type.startsWith('decision.')) soon();
  });
  function back() {
    if (document.visibilityState === 'visible') soon();
  }

  const groups = $derived(askGroups(now?.cards ?? []));
  const order = $derived(groups.flatMap((g) => g.cards));
  /** The chosen ask; with none chosen the panel previews the first one, but keys do nothing. */
  const chosen = $derived(order.find((c) => c.id === selectedId) ?? null);
  const selected = $derived(chosen ?? order[0] ?? null);
  /** Takes a new read of the queue. A change the owner did not make pauses the keys; a chosen ask that went away
   *  hands the choice to the ask that followed it (or, at the end, the one before). */
  function apply(n: Now) {
    const before = order.map((c) => c.id);
    now = n;
    const ids = order.map((c) => c.id);
    // Pause the keys when an ask arrived, or one left that the owner did not answer here.
    const arrived = ids.some((id) => !before.includes(id));
    const leftElsewhere = before.some((id) => !ids.includes(id) && !mine[id]);
    if (before.length && (arrived || leftElsewhere)) keysFrom = Math.max(keysFrom, Date.now() + SETTLE_MS);
    if (selectedId && !ids.includes(selectedId)) {
      const at = before.indexOf(selectedId);
      const next =
        before.slice(at + 1).find((id) => ids.includes(id)) ??
        before.slice(0, Math.max(at, 0)).reverse().find((id) => ids.includes(id)) ??
        null;
      choose(next);
    }
  }
  function choose(id: string | null) {
    if (id !== selectedId) keysFrom = Math.max(keysFrom, Date.now() + READ_FIRST_MS);
    selectedId = id;
  }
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
    if (busy || cardBusy) return;
    busy = c.id;
    mine[c.id] = true;
    // CER-637: a plan an agent approved for the owner is approved by the owner's own Approve and create.
    const work = c.work_id;
    const ok =
      c.owner_confirms && work
        ? await live.resolveDecision(c.id, () => api.approvePlan(work, c.id), work)
        : await live.resolveDecision(c.id, () => api.answer(c.id, option), c.work_id);
    busy = null;
    if (!ok) delete mine[c.id];
    // When the chosen ask was answered, the next one takes its place (after the read pause); answering another
    // row from its chip leaves the choice alone.
    if (ok) await load();
  }

  const APPROVE_AND_CREATE = 'Approve and create';
  /** A task with no options is cleared with Done; a plan an agent approved for the owner, with Approve and create. */
  function answers(c: Card): string[] {
    if (c.owner_confirms) return c.work_id ? [APPROVE_AND_CREATE] : [];
    return c.options.length ? c.options : c.kind === 'task' || c.kind === 'command' ? ['Done'] : [];
  }

  function move(by: number) {
    if (!order.length) return;
    // The first j/k chooses the ask already previewed; later ones move.
    const at = order.findIndex((c) => c.id === chosen?.id);
    const next = at < 0 ? order[0] : order[Math.min(order.length - 1, Math.max(0, at + by))];
    choose(next.id);
    document.querySelector(`[data-row="${next.id}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  function pick(id: string) {
    choose(id);
    // Narrow screens show the ask in full under the queue: bring it into view.
    if (window.matchMedia('(max-width: 900px)').matches) {
      requestAnimationFrame(() => document.querySelector('.detail')?.scrollIntoView({ block: 'start', behavior: 'smooth' }));
    }
  }

  /** Why a number key did nothing, shown in the strip. */
  let hint = $state('');
  let hintTimer: ReturnType<typeof setTimeout> | undefined;
  function say(text: string) {
    hint = text;
    clearTimeout(hintTimer);
    hintTimer = setTimeout(() => (hint = ''), 4000);
  }
  /** `g` starts the app's go-to chords (`g o` is Room): the key after it belongs to the app, not to this page. */
  let leaderAt = 0;
  /** Runs before the app's own key handler (capture), so j, k and Enter here are this page's; a key it handles
   *  is marked done and the app's handler leaves it alone. */
  function keydown(e: KeyboardEvent) {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || ui.modal || ui.help || ui.peek) return;
    const t = e.target as HTMLElement | null;
    if (t?.closest('input, textarea, select, [contenteditable="true"]')) return;
    if (e.key === 'g') {
      leaderAt = Date.now();
      return;
    }
    if (Date.now() - leaderAt < 900) return;
    // j and k move from anywhere on the page; Enter, Space and the answer keys belong to a focused control.
    if (e.key === 'j' || e.key === 'ArrowDown') move(1);
    else if (e.key === 'k' || e.key === 'ArrowUp') move(-1);
    else if (t?.closest('a, button, summary, [role="button"]')) return;
    else if (/^[1-9]$/.test(e.key) || e.key === 'Enter' || e.key === 'o') {
      if (e.repeat) return e.preventDefault();
      if (!chosen) {
        if (order.length) say('Press j or click an ask to choose it before answering with a key.');
        return;
      }
      if (e.key === 'o') {
        if (!chosen.work_id) return;
        navigate(workPath(chosen.work_id));
      } else if (e.key === 'Enter') {
        document.querySelector<HTMLInputElement>(`[data-now="${chosen.id}"] [data-other]`)?.focus();
      } else {
        if (Date.now() < keysFrom) {
          say('The queue just changed: check the ask on the right, then press the key again.');
          return e.preventDefault();
        }
        const o = answers(chosen)[Number(e.key) - 1];
        if (!o) return;
        hint = '';
        void answer(chosen, o);
      }
    } else return;
    e.preventDefault();
  }
</script>

<svelte:window onkeydowncapture={keydown} onfocus={back} />
<svelte:document onvisibilitychange={back} />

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
      <p class="muted">Couldn't load what waits on you. <button class="btn small" onclick={() => load()}>Retry</button></p>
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
          <span class="keys" aria-hidden="true"><kbd>j</kbd> <kbd>k</kbd> choose · <kbd>1</kbd>…<kbd>9</kbd> answer the chosen ask · <kbd>↵</kbd> own words · <kbd>o</kbd> item</span>
          {#if hint}<span class="hint" role="status" data-key-hint>{hint}</span>{/if}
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
                    class:sel={chosen?.id === c.id}
                    class:preview={!chosen && selected?.id === c.id}
                    data-row={c.id}
                    data-chosen={chosen?.id === c.id ? 'true' : undefined}
                    onclick={() => pick(c.id)}
                    onkeydown={() => {}}
                    role="presentation"
                  >
                    <span class="ask" title={c.headline}>{c.headline || first(c.what || c.ask)}</span>
                    <span class="meta">
                      <span>{c.asker}</span>
                      {#if c.gate_for}<span class="gate">{c.gate_for} gate</span>{/if}
                      {#if c.work}<span class="on-item">on <IdRef id={c.work.id} /></span>{/if}
                      {#if c.liveness}<span class="gone" title={c.liveness}>asker gone</span>{/if}
                      {#if c.explain_asked}<span class="gone">explanation asked</span>{/if}
                      {#if c.owner_confirms}<span class="gone">said yes for you · needs you</span>{/if}
                      {#if c.unblocks && c.why_given && !c.merge}<span class="blocks" title={c.unblocks}>blocks {first(c.unblocks)}</span>{/if}
                    </span>
                    <span class="age" title={c.opened_at}>{agoText(c.opened_at, clock.now)}</span>
                    {#if answers(c).length}
                      <span class="chips" role="group" aria-label="Answer {c.id}">
                        {#each answers(c).slice(0, 3) as o, i (o)}
                          <button
                            class="chip"
                            disabled={busy !== null || cardBusy}
                            onclick={(e) => (e.stopPropagation(), void answer(c, o))}
                            title={c.descriptions[i] || o}
                            aria-label="{o}: answer {c.id}">{o}</button
                          >
                        {/each}
                        {#if !c.owner_confirms && c.options.length > 3}<span class="more">+{c.options.length - 3}</span>{/if}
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
            {#key selected.id}<NowCard card={selected} keys={!!chosen} bind:busy={cardBusy} locked={busy !== null} onsending={(id) => (mine[id] = true)} onanswered={() => load()} />{/key}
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
  .row.preview {
    box-shadow: inset 2px 0 0 var(--text-3, var(--border));
  }
  .hint {
    color: var(--warning-ink);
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
  .gone {
    flex-shrink: 0;
    color: var(--amber-ink);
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
    /* Hidden but still in the tab order, so keyboard focus reveals them. */
    opacity: 0;
  }
  .row.sel .chips,
  .row:hover .chips,
  .row:focus-within .chips {
    opacity: 1;
  }
  .chip {
    max-width: 150px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-height: 26px;
    padding: 2px 12px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: transparent;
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
  @media (pointer: coarse) {
    .chip {
      min-height: 44px;
    }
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
      opacity: 1;
    }
    .keys {
      display: none;
    }
    .page {
      padding: var(--s3) var(--s4) 48px;
    }
  }
</style>
