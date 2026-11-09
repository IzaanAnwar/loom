<script lang="ts">
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { decisionPath, link, workPath } from '../../lib/router.svelte';
  import { STAGE_LABEL } from '../../lib/stages';
  import type { Message, RoomRef, Stage } from '../../lib/types';
  import { GLYPH, isOwner, pieces, refsIn, sender } from './room';

  let {
    m,
    refs,
    head = true,
    replies = 0,
    repliers = [],
    lastReplyAt,
    open = false,
    onthread,
  }: {
    m: Message;
    refs: Record<string, RoomRef>;
    head?: boolean;
    replies?: number;
    repliers?: string[];
    lastReplyAt?: string;
    open?: boolean;
    onthread?: () => void;
  } = $props();

  const LONG = 600;
  let expanded = $state(false);
  const long = $derived(m.text.length > LONG || m.text.split('\n').length > 10);
  const cards = $derived(refsIn(m.text, refs).slice(0, 3));
  const g = $derived(GLYPH[m.kind]);

  function href(r: RoomRef): string {
    if (r.kind === 'work') return workPath(r.id);
    if (r.kind === 'decision') return decisionPath(r.id);
    if (r.kind === 'artefact') return `/api/artefacts/${encodeURIComponent(r.id)}/file`;
    return r.id;
  }
  const external = (r: RoomRef) => r.kind === 'pr' || r.kind === 'artefact';
  const stateLabel = (r: RoomRef) => (r.kind === 'work' && r.state ? (STAGE_LABEL[r.state as Stage] ?? r.state) : (r.state ?? ''));
  const short = (r: RoomRef) => (r.kind === 'pr' ? r.title.split(' ')[0] : r.id);
</script>

<article class="post" class:cont={!head} class:mine={isOwner(m)} class:open data-post={m.id} data-msg={m.id} tabindex="-1">
  {#if head}
    <header>
      <strong class="from">{sender(m)}</strong>
      {#if g.glyph}<span class="glyph {m.kind}" title={g.label} aria-label={g.label}>{g.glyph}</span>{/if}
      {#if m.to !== 'all'}<span class="to">to {m.to === 'owner' ? 'you' : m.to}</span>{/if}
      <time datetime={m.at} title={new Date(m.at).toLocaleString()}>{ago(m.at, clock.now)}</time>
    </header>
  {/if}
  <p class="text" class:clamp={long && !expanded}>
    {#each pieces(m.text, refs) as p, i (i)}
      {#if 'ref' in p}
        <a class="ref" href={href(refs[p.ref])} onclick={external(refs[p.ref]) ? undefined : link} target={external(refs[p.ref]) ? '_blank' : undefined} rel={external(refs[p.ref]) ? 'noopener' : undefined}>{short(refs[p.ref])}</a>
      {:else}{p.text}{/if}
    {/each}
  </p>
  {#if long}<button class="more" onclick={() => (expanded = !expanded)}>{expanded ? 'Show less' : 'Show more'}</button>{/if}
  {#if cards.length}
    <ul class="cards">
      {#each cards as r (r.id)}
        <li class="card">
          {#if r.image}<img src={r.image} alt="" loading="lazy" width="40" height="28" />{/if}
          <span class="cid">{short(r)}</span>
          <span class="ctitle">{r.kind === 'pr' ? r.title.split(' ').slice(1).join(' ') : r.title}</span>
          {#if stateLabel(r)}<span class="cstate">{stateLabel(r)}</span>{/if}
          {#if r.proofs}<span class="cstate">{r.proofs}</span>{/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if onthread && (replies || open)}
    <button class="thread" onclick={onthread}>
      {#if replies}
        <strong>{replies} {replies === 1 ? 'reply' : 'replies'}</strong>
        <span>{repliers.slice(0, 3).join(', ')}{lastReplyAt ? ` · last ${ago(lastReplyAt, clock.now)}` : ''}</span>
      {:else}
        <strong>Reply</strong><span>no reply yet</span>
      {/if}
    </button>
  {/if}
</article>

<style>
  .post {
    display: grid;
    gap: 2px;
    padding: var(--s2) var(--s4) 2px;
    border-radius: var(--radius-sm);
    min-width: 0;
    outline: none;
  }
  .post.cont {
    padding-top: 0;
  }
  .post:hover,
  .post:focus-visible {
    background: var(--surface-hover);
  }
  .post:focus-visible {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  header {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    min-width: 0;
    flex-wrap: wrap;
  }
  .from {
    font-size: var(--text-sm);
  }
  .mine .from {
    color: var(--accent-ink);
  }
  .glyph {
    display: inline-grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border-radius: var(--radius-pill);
    background: var(--surface-sunken);
    color: var(--text-2);
    font-size: 11px;
    font-weight: 700;
  }
  .glyph.request {
    background: var(--amber-soft);
    color: var(--amber-ink);
  }
  .glyph.handoff {
    background: var(--accent-soft);
    color: var(--accent-ink);
  }
  .to,
  time {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .text {
    margin: 0;
    font-size: var(--text-sm);
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .clamp {
    display: -webkit-box;
    -webkit-line-clamp: 8;
    line-clamp: 8;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .ref {
    font-family: var(--mono);
    font-size: 0.95em;
  }
  .more,
  .thread {
    justify-self: start;
    border: 0;
    background: none;
    padding: 2px 0;
    color: var(--accent-ink);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .thread {
    display: inline-flex;
    gap: var(--s2);
    align-items: baseline;
    flex-wrap: wrap;
  }
  .thread span {
    color: var(--text-3);
  }
  .cards {
    display: grid;
    gap: 4px;
    margin: 4px 0 2px;
    padding: 0;
    list-style: none;
    max-width: 560px;
  }
  .card {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 28px;
    padding: 2px var(--s2);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface);
    font-size: var(--text-xs);
    min-width: 0;
  }
  .card img {
    flex: none;
    object-fit: cover;
    border-radius: 3px;
  }
  .cid {
    flex: none;
    font-family: var(--mono);
    color: var(--text-2);
  }
  .ctitle {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .cstate {
    flex: none;
    color: var(--text-3);
  }
</style>
