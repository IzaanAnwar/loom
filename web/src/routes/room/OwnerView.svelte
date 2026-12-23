<script lang="ts">
  import type { ItemStatus, OwnerRoom, Settled } from '../../lib/types';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { decisionPath, link } from '../../lib/router.svelte';
  import { askGroups } from '../../lib/needs';
  import NowCard from '../now/NowCard.svelte';
  import StatusCard from './StatusCard.svelte';
  import { deskPath, hue, initials, sender } from './room';

  /** The room's front page (LOOM-316), answering in order: what needs you, what your sessions said to you, where
   *  each item in play stands and what changed since you looked, and what you settled today. `needs` shows every
   *  card and the messages waiting on you, nothing else. */
  let {
    data,
    items,
    error,
    mode,
    onchange,
    onseen,
  }: {
    data: OwnerRoom | null;
    /** The items in play, loaded on their own (they read each item's proofs). */
    items: ItemStatus[] | null;
    error: string | null;
    mode: 'overview' | 'needs';
    onchange: () => void;
    onseen: (work?: string) => void;
  } = $props();

  const cards = $derived(data?.now.cards ?? []);
  /** Gates first, then questions, then tasks: the order the Needs you page shows (`askGroups`). */
  const groups = $derived(askGroups(cards));
  const shown = $derived(groups.flatMap((g) => g.cards).slice(0, mode === 'needs' ? undefined : 3));
  const messages = $derived(data?.now.needs.messages ?? []);
  const conflicts = $derived(data?.now.needs.conflicts ?? []);
  const reviews = $derived(data?.now.needs.reviews ?? []);
  /** The one count every surface shows: asks, messages, answers that disagree and reviews (`needs_me`). */
  const count = $derived(data?.now.needs.count ?? 0);
  const deskNew = $derived((data?.desk ?? []).filter((t) => t.unread > 0 || t.open > 0));
  const changed = $derived((items ?? []).filter((s) => s.changed > 0).length);
  const STATE: Record<Settled['state'], string> = { open: 'Open', answered: 'Answered · the session acts on it', done: 'Done', dropped: 'Dropped' };
  const threadOf = (session: string | null) => deskPath(session ?? 'all');
</script>

<div class="owner" data-owner-view={mode}>
  {#if error}
    <div class="state-box" role="alert"><strong>The room didn't load.</strong><span>{error}</span><button class="btn small" onclick={onchange}>Try again</button></div>
  {:else if !data}
    <div class="skel-wrap" aria-hidden="true">{#each [0, 1, 2] as i (i)}<div class="skel"></div>{/each}</div>
  {:else}
    {#if mode === 'overview'}
      <p class="lede" data-lede>
        {#if count}<strong>{count} {count === 1 ? 'thing needs' : 'things need'} you.</strong>{:else}<strong>Nothing needs you.</strong>{/if}
        {#if deskNew.length} {deskNew.length} {deskNew.length === 1 ? 'session wrote' : 'sessions wrote'} to you.{/if}
        {#if changed} {changed} {changed === 1 ? 'item moved' : 'items moved'} since you looked.{/if}
      </p>
    {/if}

    <section aria-labelledby="needs-h">
      <div class="sh">
        <h2 id="needs-h" class:sr={mode === 'needs'}>Needs you{#if count}<span class="n">{count}</span>{/if}</h2>
        {#if mode === 'overview' && count > shown.length}<a href="/room/owner" onclick={link} class="more" data-needs-all>All {count}</a>{/if}
      </div>
      {#if !count}
        <p class="empty">You're clear. New questions, approvals and tasks from sessions land here first.</p>
      {/if}
      <div class="cards">
        {#if mode === 'needs'}
          {#each groups as g (g.key)}
            <h3 class="sub">{g.label} <span class="gn">{g.cards.length}</span></h3>
            {#each g.cards as c (c.id)}<NowCard card={c} compact onanswered={onchange} />{/each}
          {/each}
        {:else}
          {#each shown as c (c.id)}<NowCard card={c} compact onanswered={onchange} />{/each}
        {/if}
      </div>
      {#if messages.length && (mode === 'needs' || !cards.length)}
        <h3 class="sub">Messages waiting on you</h3>
        <ul class="msgs">
          {#each messages.slice(0, mode === 'needs' ? 50 : 5) as m (m.id)}
            <li>
              <a href={threadOf(m.from_session)} onclick={link} data-owner-msg={m.id}>
                <span class="av" style:--h={hue(sender(m))} aria-hidden="true">{initials(sender(m))}</span>
                <strong>{sender(m)}</strong>{#if m.kind === 'request'}<span class="q">question</span>{/if}
                <span class="t">{m.text}</span>
                <time datetime={m.at}>{ago(m.at, clock.now)}</time>
              </a>
            </li>
          {/each}
        </ul>
      {/if}
      {#if mode === 'needs' && conflicts.length}
        <h3 class="sub">Answers that disagree</h3>
        <ul class="msgs" data-conflicts>
          {#each conflicts as c (`${c.decision}-${c.at}`)}
            <li><a href={decisionPath(c.decision)} onclick={link}><strong>{c.decision}</strong><span class="t">{c.what}: “{c.standing}” or “{c.other_answer}”</span><time datetime={c.at}>{ago(c.at, clock.now)}</time></a></li>
          {/each}
        </ul>
      {/if}
      {#if mode === 'needs' && reviews.length}
        <h3 class="sub">Reviews asked of you</h3>
        <ul class="msgs" data-reviews>
          {#each reviews as pr (pr.url)}
            <li><a href={pr.url} target="_blank" rel="noopener"><strong>#{pr.number}</strong><span class="t">{pr.title}</span></a></li>
          {/each}
        </ul>
      {/if}
    </section>

    {#if mode === 'overview'}
      <section aria-labelledby="desk-h">
        <div class="sh"><h2 id="desk-h">Your desk</h2></div>
        {#if !deskNew.length}
          <p class="empty">No new words from sessions. Write to one from the rail, or to everyone.</p>
        {:else}
          <ul class="desk">
            {#each deskNew as t (t.id)}
              <li>
                <a href={deskPath(t.desk)} onclick={link} data-desk-row={t.desk}>
                  <span class="av" style:--h={hue(t.label)} aria-hidden="true">{t.desk === 'all' ? '∗' : initials(t.label)}</span>
                  <strong>{t.label}</strong>
                  {#if t.open}<span class="q">{t.open} {t.open === 1 ? 'question' : 'questions'}</span>{/if}
                  <span class="t">{t.last ?? ''}</span>
                  {#if t.last_at}<time datetime={t.last_at}>{ago(t.last_at, clock.now)}</time>{/if}
                </a>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section aria-labelledby="items-h">
        <div class="sh">
          <h2 id="items-h">Items in play</h2>
          {#if items?.some((s) => s.changed)}<button class="btn ghost small" onclick={() => onseen()} data-seen-all>Mark all seen</button>{/if}
        </div>
        {#if !items}
          <div class="grid" aria-hidden="true">{#each [0, 1] as i (i)}<div class="skel"></div>{/each}</div>
        {:else if !items.length}
          <p class="empty">No item on Now moved since you looked, and no agent works on one.</p>
        {:else}
          <div class="grid">{#each items as s (s.id)}<StatusCard status={s} onseen={(id) => onseen(id)} />{/each}</div>
        {/if}
      </section>
    {/if}

    {#if data.settled.length}
      <section aria-labelledby="settled-h">
        <div class="sh"><h2 id="settled-h">Settled today</h2></div>
        <ul class="settled">
          {#each data.settled as d (d.id)}
            <li data-settled={d.id} data-state={d.state}>
              <a href={decisionPath(d.id)} onclick={link} class="sid">{d.id}</a>
              <span class="sw">{d.what}</span>
              {#if d.answer}<span class="sa">“{d.answer}”</span>{/if}
              <span class="ss {d.state}">{STATE[d.state]}</span>
              {#if d.check}<span class="chk" class:fail={!d.check.passed} title={d.check.note}>{d.check.passed ? 'checked ✓' : 'check failed ✗'}</span>{/if}
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  {/if}
</div>

<style>
  .owner {
    display: grid;
    align-content: start;
    gap: var(--s5);
    max-width: 980px;
    padding: var(--s4) var(--s4) var(--s6);
    min-width: 0;
  }
  .lede {
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-md);
  }
  .lede strong {
    color: var(--text);
  }
  section {
    display: grid;
    gap: var(--s2);
    min-width: 0;
  }
  .sh {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s2);
  }
  h2 {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .n {
    min-width: 18px;
    padding: 0 5px;
    border-radius: var(--radius-pill);
    background: var(--red);
    color: #fff;
    font-size: var(--text-xs);
    line-height: 18px;
    text-align: center;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  .gn {
    font-weight: 400;
  }
  .sub {
    margin: var(--s2) 0 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  .more {
    font-size: var(--text-xs);
  }
  .cards,
  .grid {
    display: grid;
    gap: var(--s3);
    min-width: 0;
  }
  .grid {
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 340px), 1fr));
  }
  .empty {
    margin: 0;
    padding: var(--s3);
    border: 1px dashed var(--line);
    border-radius: var(--radius);
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .msgs,
  .desk,
  .settled {
    display: grid;
    /* A long unbroken last line must not size the list past its card. */
    grid-template-columns: minmax(0, 1fr);
    gap: 1px;
    margin: 0;
    padding: 0;
    list-style: none;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    overflow: hidden;
  }
  .msgs a,
  .desk a {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-width: 0;
    padding: 8px var(--s3);
    color: var(--text);
    font-size: var(--text-sm);
    text-decoration: none;
  }
  .msgs li + li,
  .desk li + li,
  .settled li + li {
    border-top: 1px solid var(--line);
  }
  .msgs a:hover,
  .desk a:hover {
    background: var(--surface-hover);
  }
  .av {
    flex: none;
    display: inline-grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border-radius: 6px;
    background: hsl(var(--h) 45% 88%);
    color: hsl(var(--h) 45% 26%);
    font-size: 10px;
    font-weight: 700;
  }
  :global(:root[data-theme='dark']) .av {
    background: hsl(var(--h) 30% 26%);
    color: hsl(var(--h) 55% 84%);
  }
  @media (prefers-color-scheme: dark) {
    :global(:root:not([data-theme='light'])) .av {
      background: hsl(var(--h) 30% 26%);
      color: hsl(var(--h) 55% 84%);
    }
  }
  strong {
    flex: none;
  }
  .q {
    flex: none;
    padding: 0 6px;
    border-radius: var(--radius-pill);
    background: var(--amber-soft);
    color: var(--amber-ink);
    font-size: var(--text-xs);
    line-height: 18px;
  }
  .t {
    flex: 1;
    min-width: 0;
    color: var(--text-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  time {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .settled li {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 4px var(--s2);
    padding: 8px var(--s3);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .sid {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .sw {
    flex: 1 1 18ch;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .sa {
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .ss,
  .chk {
    flex: none;
    padding: 0 7px;
    border-radius: var(--radius-pill);
    background: var(--surface-sunken);
    color: var(--text-2);
    font-size: var(--text-xs);
    line-height: 18px;
  }
  .ss.answered {
    background: var(--accent-soft);
    color: var(--accent-ink);
  }
  .ss.done,
  .chk {
    background: var(--green-soft);
    color: var(--green-ink);
  }
  .chk.fail {
    background: var(--red-soft);
    color: var(--red-ink);
  }
  .state-box {
    display: grid;
    gap: var(--s2);
    justify-items: start;
    padding: var(--s4);
    border: 1px solid var(--red);
    border-radius: var(--radius);
    background: var(--red-soft);
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
  .skel-wrap {
    display: grid;
    gap: var(--s3);
  }
  .skel {
    height: 96px;
    border-radius: var(--radius);
    background: var(--surface-sunken);
  }
  @media (max-width: 760px) {
    .owner {
      padding: var(--s3) var(--s3) var(--s5);
    }
  }
</style>
